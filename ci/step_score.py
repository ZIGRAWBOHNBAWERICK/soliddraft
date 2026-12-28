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

  opens      every body the file declares opens, solids as solids
  shape      OpenCASCADE finds the same solids in the file and in what SolidDraft writes back:
             as many, all valid, volume and area within 0.1%, and the numbers SolidDraft shows
             agree with them. An assembly's placed volume must agree too
  draws      every body draws as a closed mesh, with no face missing or folded
  tolerance  every body is exact or says how far its faces are apart, at every edge
  reopens    saved and opened again by a fresh session, it is the same part
  hole       every part with a flat face takes a hole that OpenCASCADE finds valid and of the
             right size, and that draws and reopens

"soliddraft step-check" opens, draws, saves and drills. OpenCASCADE (OCP_PYTHON is a Python
with the ocp-8.0 set of ci/downloads.json) reads the same files. This script only compares.
An item that does not apply has no point to lose: a hole where no face is flat, or a shape
that OpenCASCADE itself cannot read whole. "planted" breaks good files on purpose and fails
unless the score sees each fault.
"""
import argparse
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
                archived.append(row)
                break
            try:
                data = sources.ask(address, None)
                data = gzip.decompress(data) if address.endswith('.gz') else data
            except (sources.Failed, OSError) as error:
                absent[row['id']] = str(error)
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
                          '--max-time', '3000', '-o', archive, address], capture_output=True, text=True)
    if got and got.returncode:
        return {row['id']: 'its archive: ' + got.stderr.strip().splitlines()[-1] for row in files}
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

def occ(request):
    """What OpenCASCADE reads. `request` names the source and the folder step-check wrote."""
    from OCP.Bnd import Bnd_Box
    from OCP.BRep import BRep_Tool
    from OCP.BRepAdaptor import BRepAdaptor_Surface
    from OCP.BRepAlgoAPI import BRepAlgoAPI_Common, BRepAlgoAPI_Cut
    from OCP.BRepBndLib import BRepBndLib
    from OCP.BRepCheck import BRepCheck_Analyzer
    from OCP.BRepClass3d import BRepClass3d_SolidClassifier
    from OCP.BRepGProp import BRepGProp
    from OCP.BRepMesh import BRepMesh_IncrementalMesh
    from OCP.BRepPrimAPI import BRepPrimAPI_MakeCylinder
    from OCP.GeomAbs import GeomAbs_Plane
    from OCP.GeomLib import GeomLib_IsPlanarSurface
    from OCP.gp import gp_Ax2, gp_Dir, gp_Pnt
    from OCP.GProp import GProp_GProps
    from OCP.IFSelect import IFSelect_RetDone
    from OCP.ShapeFix import ShapeFix_Shape
    from OCP.STEPControl import STEPControl_Reader
    from OCP.TopAbs import TopAbs_FACE, TopAbs_IN, TopAbs_REVERSED, TopAbs_SOLID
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

    def volume(shape):
        found = GProp_GProps()
        BRepGProp.VolumeProperties_s(shape, found)
        return found

    def meshed(shape):
        """The volume inside a fine mesh and its area, where the integral over a face can be off."""
        box, skin = volume(shape), GProp_GProps()
        BRepGProp.SurfaceProperties_s(shape, skin)
        # Fine beside the part's thickness, not only its size.
        size = min(abs(box.Mass()) ** (1 / 3) * 2e-4, abs(box.Mass() / (skin.Mass() or 1.0)) * 5e-4) or 1e-3
        BRepMesh_IncrementalMesh(shape, size, False, 0.05, False)
        total, area, at = 0.0, 0.0, box.CentreOfMass()
        for face in each(shape, TopAbs_FACE):
            place = TopLoc_Location()
            mesh = BRep_Tool.Triangulation_s(TopoDS.Face(face), place)
            if mesh is None:
                return None, None
            move = place.Transformation()
            points = [mesh.Node(i).Transformed(move) for i in range(1, mesh.NbNodes() + 1)]
            points = [(p.X() - at.X(), p.Y() - at.Y(), p.Z() - at.Z()) for p in points]
            sign = -1 if face.Orientation() == TopAbs_REVERSED else 1
            for i in range(1, mesh.NbTriangles() + 1):
                a, b, c = (points[n - 1] for n in mesh.Triangle(i).Get())
                area += math.dist((0, 0, 0), [
                    (b[1] - a[1]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[1] - a[1]),
                    (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2]),
                    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])]) / 2
                total += sign * (a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2])
                                 + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6
        return abs(total), area

    def flat(face):
        # Some programs write a plane as a spline.
        return BRepAdaptor_Surface(face).GetType() == GeomAbs_Plane or GeomLib_IsPlanarSurface(
            BRep_Tool.Surface_s(face), 1e-6).IsPlanar()

    def solid(shape):
        inside, skin = volume(shape), GProp_GProps()
        BRepGProp.SurfaceProperties_s(shape, skin)
        valid = BRepCheck_Analyzer(shape).IsValid()
        facts = {'volume': abs(inside.Mass()), 'area': skin.Mass(), 'valid': valid,
                 'faces': sum(1 for _ in each(shape, TopAbs_FACE)),
                 'flat': sum(flat(TopoDS.Face(face)) for face in each(shape, TopAbs_FACE))}
        if not valid:
            fixed = ShapeFix_Shape(shape)
            fixed.Perform()
            facts['mended'] = BRepCheck_Analyzer(fixed.Shape()).IsValid()
        return facts

    def read(path):
        if not pathlib.Path(path).exists():
            return None
        try:
            whole = shape(path)
            if whole is None or whole.IsNull():
                return {'solids': [], 'loose_faces': 0}
            alike, solids = [], []
            for one in each(whole, TopAbs_SOLID):
                own = one.Located(TopLoc_Location())
                index = next((i for i, other in enumerate(alike) if own.IsPartner(other)), len(alike))
                if index == len(alike):
                    alike.append(own)
                    solids.append(solid(own) | {'centres': []})
                at = volume(one).CentreOfMass()
                solids[index]['centres'].append([at.X(), at.Y(), at.Z()])
            loose = sum(1 for _ in each(whole, TopAbs_FACE, TopAbs_SOLID))
            return {'solids': solids, 'loose_faces': loose}
        except Exception as error:
            return {'refused': f'{type(error).__name__}: {error}'}

    def inside(solid, spot):
        """The share of the drill that is material, by points: the judge where its Boolean and
        ours differ."""
        n = spot['into']
        across = [n[1], -n[0], 0.0] if abs(n[2]) < 0.9 else [0.0, n[2], -n[1]]
        across = [x / math.hypot(*across) for x in across]
        other = [n[1] * across[2] - n[2] * across[1], n[2] * across[0] - n[0] * across[2],
                 n[0] * across[1] - n[1] * across[0]]
        test, hits, count, rolls = BRepClass3d_SolidClassifier(), 0, 600, random.Random(1)
        test.Load(solid)
        for _ in range(count):
            angle, down = rolls.random() * 2 * math.pi, rolls.random() * spot['depth']
            out = spot['diameter'] / 2 * math.sqrt(rolls.random())
            test.Perform(gp_Pnt(*(p + out * (math.cos(angle) * a + math.sin(angle) * b) + down * c
                                  for p, a, b, c in zip(spot['points'][0], across, other, n))), 1e-7)
            hits += test.State() == TopAbs_IN
        return hits / count

    def drilled(path, spot):
        """What OpenCASCADE takes from each solid when it drills the same hole itself, found two
        ways: by what is left, and by what the drill and the solid share."""
        at, into, reach = spot['points'][0], spot['into'], Bnd_Box()
        whole = shape(path)
        BRepBndLib.Add_s(whole, reach)
        far = reach.CornerMin().Distance(reach.CornerMax())

        def drill(back):
            start = gp_Pnt(*(p - back * n for p, n in zip(at, into)))
            return BRepPrimAPI_MakeCylinder(gp_Ax2(start, gp_Dir(*into)), spot['diameter'] / 2, spot['depth'] + back).Shape()
        found = []
        for one in each(whole, TopAbs_SOLID):
            size = abs(volume(one).Mass())
            left, shared, front = (BRepAlgoAPI_Cut(one, drill(0)), BRepAlgoAPI_Common(one, drill(0)),
                                   BRepAlgoAPI_Common(one, drill(far)))
            if not all(made.IsDone() for made in (left, shared, front)):
                return None
            found.append({'volume': size, 'cut': size - abs(volume(left.Shape()).Mass()),
                          'shared': abs(volume(shared.Shape()).Mass()),
                          # With all that stands in front of the face, in the way of the drill.
                          'front': abs(volume(front.Shape()).Mass())})
            if request.get('fine'):
                found[-1]['inside'] = inside(one, spot)
        return found

    out = pathlib.Path(request['out'])
    answer = {'source': read(request['source']), 'whole': read(out / 'whole.step'), 'parts': {}}
    for index, spot in request['parts'].items():
        folder = out / f'part-{index}'
        facts = {'part': read(folder / 'part.step'), 'hole': read(folder / 'hole.step')}
        if spot and facts['hole'] and facts['part'] and facts['part'].get('solids'):
            try:
                facts['drilled'] = drilled(folder / 'part.step', spot)
            except Exception as error:
                facts['drilled_refused'] = str(error)
        answer['parts'][index] = facts
    if request.get('fine') and answer['source'].get('solids'):
        alike = []
        for one in each(shape(request['source']), TopAbs_SOLID):
            own = one.Located(TopLoc_Location())
            if not any(own.IsPartner(other) for other in alike):
                alike.append(own)
        for facts, one in zip(answer['source']['solids'], alike):
            facts['meshed'], facts['meshed_area'] = meshed(one)
    return answer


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
            'surfaces': count(b'SHELL_BASED_SURFACE_MODEL', b'FACE_BASED_SURFACE_MODEL', b'GEOMETRIC_SET',
                              b'GEOMETRIC_CURVE_SET'),
            'uncertainty': max(stated) if stated else None}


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
        code = child.wait()
    if why or code == 0:
        return why
    said = pathlib.Path(f'{log}.err').read_text(errors='replace')
    panic = re.search(r'panicked at [^\n]*\n([^\n]*)', said)
    return 'ended by itself: ' + (panic[1] if panic else f'exit {code}')


def look(source, soliddraft, python, seconds, megabytes, truth=None):
    """Everything both programs say of one file. OpenCASCADE reads `truth` when it is given."""
    truth = truth or source
    with tempfile.TemporaryDirectory(prefix='step-score-') as scratch:
        scratch = pathlib.Path(scratch)
        log, out = scratch / 'app.jsonl', scratch / 'out'
        environment = scratch / 'home'
        environment.mkdir()
        command = ['env', f'XDG_CONFIG_HOME={environment}', f'XDG_DATA_HOME={environment}',
                   str(soliddraft), 'step-check', str(source), '--out', str(out)]
        stopped = limited(command, seconds, megabytes, log)
        stages = [json.loads(line) for line in log.read_text().splitlines() if line.endswith('}')]
        if stopped:
            stopped = f"{DOING.get(stages[-1]['stage'] if stages else 'read', 'the next step')} {stopped}"
        spots = {str(s['part']): None for s in stages if s['stage'] == 'measured'}
        for s in stages:
            if s['stage'] == 'hole' and s['place'] and (s['answer'] or {}).get('ok'):
                spots[str(s['part'])] = s['place'] | {'into': s['into']}

        def second(fine):
            request = {'source': str(truth), 'out': str(out), 'parts': spots, 'fine': fine}
            (scratch / 'request').write_text(json.dumps(request))
            halt = limited([str(python), __file__, 'occ', str(scratch / 'request'), str(scratch / 'answer')],
                           seconds, megabytes, scratch / 'occ.log')
            return {'source': {'refused': halt}, 'whole': None, 'parts': {}} if halt else json.loads(
                (scratch / 'answer').read_text())
        other = second(False)
        facts = {'declared': declared(truth), 'stopped': stopped, 'stages': stages, 'occ': other}
        # Its integral over some threads and splines is off by more than the limit. A fine mesh
        # of the same shape says which reader is right.
        try:
            why = judge(facts)[1]
            fine = why.get('shape', '').startswith('volume') or why.get('hole') == SIZE
        except Exception:
            fine = False
        if fine:
            facts['occ'] = second(True)
        return facts


SIZE = 'the hole does not have the size OpenCASCADE drills'


# --- the judgement -------------------------------------------------------------------------

def near(a, b, share=CLOSE):
    return a is not None and b is not None and abs(a - b) <= share * max(abs(a), abs(b), 1e-12)


def worded(text):
    """A refusal with its numbers and names taken out, so that one cause reads one way."""
    text = re.sub(r'^(run: )?line \d+ \([^)]*\): ', '', str(text))
    text = re.sub(r'(`[^`]*`|"[^"]*"|#\d+|Imported\d+[^,.;:]*)', 'X', text)
    return re.sub(r'-?\d+(\.\d+)?(e-?\d+)?', 'N', text).strip().rstrip('.')[:160]


def pairs(bodies, solids):
    """Each of our bodies with the solid nearest to it in size, each solid used once."""
    left = list(solids)
    for body in sorted(bodies, key=lambda b: -(b.get('volume') or 0)):
        off = lambda s: abs((body.get('volume') or 0) - s['volume']) + abs((body.get('area') or 0) - s['area'])
        best = min(left, key=off, default=None)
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
    solid = lambda bodies: sum(b.get('volume') or 0 for b in bodies if b['solid'])
    whole = solid(before)
    ours = whole - solid(hole['bodies'])
    # Without a file of the part before the hole, only the volumes shown can be compared.
    wrote, plain = ours, (seen.get('part') or {}).get('solids')
    if plain:
        wrote = sum(s['volume'] for s in plain) - sum(s['volume'] for s in seen['hole']['solids'])
    # Either reader's volume of a curved part is off by this much, more than a small hole.
    most = math.pi * (spot['diameter'] / 2) ** 2 * spot['depth']
    slack = 0.02 * most + NOISE * whole
    # The written file keeps the bodies' order, and bodies can be alike.
    index = [b['body'] for b in before if b['solid']].index(hole['body'])
    drills = seen.get('drilled') or []
    drill = drills[index] if len(drills) == sum(b['solid'] for b in before) else None
    # The written file is read by the other program, whose volumes scatter more: its shape has a
    # check of its own, and this one is of what the user is shown.
    took = lambda size: abs(ours - size) <= slack and abs(wrote - size) <= slack + 2 * CLOSE * whole
    if not drill or abs(drill['cut'] - drill['shared']) > slack:
        # It could not drill, or its two answers differ, so it is no witness: no more than the drill.
        return None if -slack < ours <= most + slack else SIZE
    if took(drill['shared']):
        return None
    if took(drill['front']):
        return 'the hole also cuts what stands in front of its face'
    return None if abs(ours - drill.get('inside', math.inf) * most) <= 0.1 * most + slack else SIZE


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
        if mesh['turned'] and mesh.get('turned_area', math.inf) > FOLD * mesh['area']:
            return 'a drawn face is folded'
        if body.get('solid') and 'volume' in body:
            # The picture may be a chord off its faces everywhere, which is much of a thin part.
            chord = CHORD * math.dist(*body['box']) if 'box' in body else 0.0
            thin = min(max(DRAWN, chord / 3 * body['area'] / max(abs(body['volume']), 1e-12)), THIN)
            if not near(mesh['volume'], body['volume'], thin) or not near(mesh['area'], body['area'], DRAWN):
                return 'the drawn mesh does not have the size of the body'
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
        ours, theirs = a['tolerance'], b['tolerance']
        if ours.get('exact') != theirs.get('exact') or not ours.get('exact') and abs(
                (ours.get('widest_mm') or 0) - (theirs.get('widest_mm') or 0)) > 1e-6:
            return 'another stated tolerance'
    return None


def judge(facts):
    """The points (True, False, or None where an item does not apply) and why each is lost."""
    said, stages, second = facts['declared'], facts['stages'], facts['occ']
    points, why = dict.fromkeys(ITEMS), {}

    def lose(item, reason):
        points[item] = False
        why.setdefault(item, reason)

    by = collections.defaultdict(dict)
    for stage in stages:
        by[stage['stage']][stage.get('part')] = stage
    refused = by['refused'].get(None)
    if not said['solids'] and not said['surfaces']:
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

    points['opens'] = True
    if opened['problems']:
        lose('opens', worded(opened['problems'][0]))
    if by['part-refused']:
        lose('opens', worded(next(iter(by['part-refused'].values()))['why']))
    if any(part and part['failed'] for part in parts.values()):
        lose('opens', 'a part opened with a step that failed')
    if not unread and len(solids) != said['solids']:
        lose('opens', 'a solid opened as surfaces' if len(solids) < said['solids'] <= len(bodies)
             else 'a body is missing' if len(solids) < said['solids'] else 'more bodies than the file declares')
    if not unread and not said['solids'] and not bodies:
        lose('opens', 'a body is missing')

    # Where the process stopped, the items after that place are lost to one cause.
    halted = facts['stopped'] or (worded(refused['why']) if refused else None)
    if unread and not by['part-refused']:
        for item in ('shape', 'draws', 'tolerance'):
            lose(item, halted or 'a part was not reached')

    # Shape, beside OpenCASCADE's own reading.
    source = second['source'] or {}
    known = source.get('solids') or []
    if not said['solids']:
        points['shape'] = None
    elif source.get('refused') or len(known) != said['solids'] or not all(
            s['volume'] > 0 and (s['valid'] or s.get('mended')) for s in known):
        why['unjudged'] = 'OpenCASCADE does not read the file whole'
    else:
        points['shape'] = True if points['shape'] is None else points['shape']
        for body, solid in pairs(solids, known):
            truth = [solid['volume'], solid.get('meshed')] if solid else []
            if solid is None or not any(near(body.get('volume'), v) for v in truth):
                lose('shape', worded(body['unmeasured']) if 'unmeasured' in body
                     else 'volume differs from OpenCASCADE')
            # Where its own fine mesh contradicts its integral of the volume, that of the area is
            # no witness either.
            elif not any(near(body.get('area'), a, 5 * CLOSE) for a in (
                    [solid.get('meshed_area') or body.get('area')] if solid.get('meshed') and not near(
                        solid['volume'], solid['meshed']) else [solid['area']])):
                lose('shape', 'area differs from OpenCASCADE')
        if len(solids) < len(known):
            lose('shape', 'a solid is missing')
        for index, part in parts.items():
            wrote = by['exported'].get(index)
            back = (second['parts'].get(str(index)) or {}).get('part')
            ours = [b for b in part['bodies'] if b['solid']] if part else []
            if not wrote or not ours:
                if ours and halted:
                    lose('shape', halted)
                continue
            if 'refused' in wrote['answer']:
                lose('shape', 'STEP export: ' + worded(wrote['answer']['refused']))
            elif not back or back.get('refused') or len(back['solids']) != len(ours):
                lose('shape', 'the written STEP file does not hold the same solids')
            elif not all(s['valid'] for s in back['solids']):
                lose('shape', 'the written STEP file is not valid in OpenCASCADE')
            # Its reading of our file beside its reading of the source, so that both are off alike.
            elif any(not near(a['volume'], b and b['volume']) for a, b in pairs(back['solids'], known)):
                lose('shape', 'the written STEP file has another volume')
        whole = by['whole'].get(None)
        if whole and points['shape']:
            total = whole['mass'].get('mass_properties', {}).get('volume_mm3')
            size = sum((body['volume'] if solid else 0) * len(solid['centres'] if solid else [])
                       for body, solid in pairs(solids, known))
            back = second['whole']
            if total is None:
                lose('shape', 'whole assembly: ' + worded(whole['mass'].get('refused', 'no volume')))
            elif not near(total, size, 2 * CLOSE):
                lose('shape', 'the whole assembly has another volume')
            elif 'refused' in whole['exported']:
                lose('shape', 'whole assembly, STEP export: ' + worded(whole['exported']['refused']))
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
            elif not stated['exact'] and (stated['unmeasured'] or stated['widest_mm'] is None):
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
    for index, part in parts.items():
        if not part or not any(b['solid'] for b in part['bodies']):
            continue
        hole, seen = by['hole'].get(index), (second['parts'].get(str(index)) or {})
        flat = any(s['flat'] for s in (seen.get('part') or {}).get('solids', []))
        if not hole:
            lose('hole', halted or 'a part was not reached')
            continue
        if not hole['flat'] and not flat:
            continue
        points['hole'] = True if points['hole'] is None else points['hole']
        if not hole['place']:
            lose('hole', 'a flat face is not known as flat' if not hole['flat'] else 'no flat face has room for a hole')
        elif 'refused' in hole['answer']:
            lose('hole', worded(hole['answer']['refused']))
        elif hole['failed']:
            lose('hole', 'the hole did not build')
        else:
            back, wrote = seen.get('hole'), by['hole-exported'].get(index)
            again = by['hole-reopened'].get(index)
            wrong = drawn_wrong(hole['drawn'], hole['bodies'])
            if any('unmeasured' in b for b in hole['bodies'] if b['solid']):
                lose('hole', 'after the hole the part has no volume')
            elif not wrote or not again:
                lose('hole', halted or 'the part with the hole was not reached')
            elif 'refused' in wrote['answer']:
                lose('hole', 'after the hole, STEP export: ' + worded(wrote['answer']['refused']))
            elif not back or back.get('refused') or not back['solids']:
                lose('hole', 'after the hole the written STEP file holds no solid')
            elif not all(s['valid'] for s in back['solids']):
                lose('hole', 'after the hole the solid is not valid in OpenCASCADE')
            elif missized(seen, hole, part['bodies']):
                lose('hole', missized(seen, hole, part['bodies']))
            elif wrong and not drawn_wrong(by['drawn'][index]['bodies'], part['bodies']):
                lose('hole', 'after the hole ' + wrong)
            elif 'refused' in again:
                lose('hole', 'after the hole: ' + worded(again['refused']))
            elif again['failed'] or differs(hole['bodies'], again['bodies']):
                lose('hole', 'the hole does not survive a save')
    return points, why


def scored(row, facts):
    points, why = judge(facts)
    stages = facts['stages']
    # Up to the picture of a part; an assembly's parts are drawn as it is built.
    shown = next((s for s in stages if s['stage'] == ('drawn' if any(
        o['stage'] == 'opened' and o['kind'] == 'part' for o in stages) else 'opened')), None)
    bodies = [b for s in stages if s['stage'] == 'measured' for b in s['bodies']]
    gaps = [b['tolerance'].get('widest_mm') or 0 for b in bodies if not b['tolerance'].get('exact')]
    stated = facts['declared']['uncertainty']
    return {'set': row['set'], 'id': row['id'], 'points': points, 'why': why,
            'seconds': shown and round(shown['seconds'], 2), 'peak_mb': shown and shown['peak_mb'] and round(shown['peak_mb']),
            'parts': next((s['parts'] for s in stages if s['stage'] == 'opened'), 0), 'bodies': len(bodies),
            'exact': sum(bool(b['tolerance'].get('exact')) for b in bodies),
            'widest_mm': max(gaps, default=None), 'uncertainty_mm': stated, 'facts': facts}


# --- the record ----------------------------------------------------------------------------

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
    order = [name for name in SETS if any(r['set'] == name for r in results)]
    lines += ['| | ' + ' | '.join(order) + ' |', '| --- |' + ' ---: |' * len(order)]
    of = {name: [r for r in results if r['set'] == name] for name in order}
    judged = {name: [r for r in of[name] if 'empty' not in r['why'] and 'absent' not in r['why']] for name in order}
    line = lambda label, value: lines.append(f'| {label} | ' + ' | '.join(str(value(n)) for n in order) + ' |')
    line('Files in the list', lambda n: len(rows(n)))
    line('Run', lambda n: sum('absent' not in r['why'] for r in of[n]))
    line('Not fetched', lambda n: sum('absent' in r['why'] for r in of[n]))
    line('Holds no body, not scored', lambda n: sum('empty' in r['why'] for r in of[n]))
    line('**Full marks**', lambda n: f"**{sum(cause(r) is None for r in judged[n])} of {len(judged[n])}**")
    for item in ITEMS:
        line(item, lambda n: '{} of {}'.format(sum(r['points'][item] is True for r in judged[n]),
                                               sum(r['points'][item] is not None for r in judged[n])))
    line('Shape not judged: OpenCASCADE does not read the file whole', lambda n: sum('unjudged' in r['why'] for r in judged[n]))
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
    """A good file of two bodies, and three copies with one fault each."""
    from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut
    from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox, BRepPrimAPI_MakeCylinder
    from OCP.gp import gp_Ax2, gp_Dir, gp_Pnt
    from OCP.STEPControl import STEPControl_AsIs, STEPControl_Writer
    drill = lambda radius: BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(12, 10, 0), gp_Dir(0, 0, 1)), radius, 20).Shape()
    plate = lambda radius: BRepAlgoAPI_Cut(BRepPrimAPI_MakeBox(40, 20, 8).Shape(), drill(radius)).Shape()
    post = BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(60, 10, 0), gp_Dir(0, 0, 1)), 6, 15).Shape()

    def write(name, *shapes):
        writer = STEPControl_Writer()
        for shape in shapes:
            writer.Transfer(shape, STEPControl_AsIs)
        writer.Write(str(pathlib.Path(folder) / f'{name}.step'))
    write('good', plate(5), post)
    write('missing-body', plate(5))
    # Under 0.5% of the plate: a wrong volume that nobody sees in a picture.
    write('wrong-volume', plate(5.1), post)
    text = (pathlib.Path(folder) / 'good.step').read_text()
    shell = re.search(r"CLOSED_SHELL\s*\(\s*'[^']*'\s*,\s*\(([^)]*)\)", text)
    faces = shell[1].split(',')
    (pathlib.Path(folder) / 'missing-face.step').write_text(
        text[:shell.start(1)] + ','.join(faces[1:]) + text[shell.end(1):])


def planted(soliddraft, python):
    """Breaks a good file and asks whether the score sees it. OpenCASCADE reads the good one."""
    wanted = {'good': None, 'missing-body': 'opens', 'missing-face': 'opens', 'wrong-volume': 'shape'}
    passed = True
    with tempfile.TemporaryDirectory(prefix='step-planted-') as folder:
        subprocess.run([str(python), __file__, 'planted-files', folder], check=True)
        for name, item in wanted.items():
            facts = look(pathlib.Path(folder) / f'{name}.step', soliddraft, python, 300, 4096,
                         truth=pathlib.Path(folder) / 'good.step')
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
        answer = occ(json.loads(pathlib.Path(sys.argv[2]).read_text()))
        pathlib.Path(sys.argv[3]).write_text(json.dumps(answer))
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
    # One line a file, so a run that is stopped goes on where it was.
    path = pathlib.Path(o.words[2])
    done = {json.loads(line)['id'] for line in path.read_text().splitlines()} if path.exists() else set()
    blank = {'points': dict.fromkeys(ITEMS), 'seconds': None, 'peak_mb': None, 'parts': 0, 'bodies': 0, 'exact': 0,
             'widest_mm': None, 'uncertainty_mm': None}
    with path.open('a') as out, concurrent.futures.ThreadPoolExecutor(o.jobs) as pool:
        def one(row):
            if row['id'] in absent:
                return {'set': row['set'], 'id': row['id'], **blank, 'why': {'absent': absent[row['id']]}}
            facts = look(place(o.words[1], row), o.soliddraft.resolve(), o.python, o.seconds, o.memory)
            try:
                return scored(row, facts)
            except Exception as error:
                # One file must not end the run. The report judges it again, and fails there.
                return {'set': row['set'], 'id': row['id'], **blank, 'why': {'script': repr(error)}, 'facts': facts}
        waiting = [pool.submit(one, row) for row in files if row['id'] not in done]
        for number, future in enumerate(concurrent.futures.as_completed(waiting), 1):
            result = future.result()
            out.write(json.dumps(result) + '\n')
            out.flush()
            first = cause(result)
            print(f"{number}/{len(waiting)} {result['set']} {result['id']} {result['seconds']} s: "
                  f"{': '.join(first) if first else next(iter(result['why'].values()), 'full marks')}", flush=True)


if __name__ == '__main__':
    main()
