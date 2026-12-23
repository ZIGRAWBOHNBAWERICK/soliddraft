#!/usr/bin/env python3
"""Write the scenario that builds and drives the 201-part test assembly.

The assembly is made here, not downloaded: ten copies of a 20-part feeder station on one bed.
A station is a base plate with a four-bar (crank 30, coupler 90, rocker 70 on a ground of
100 mm) and a slider-crank (rod 80 mm) on the same crank, their five pins, a rail, four bolts
and four washers. Turning the crank is its one freedom. Every pose below comes from the closed
form of the two loops, not from the solver.

    python3 ci/assembly-200.py            writes ci/scenarios/assembly-200.json
    python3 ci/assembly-200.py --check    fails when that file is not what this writes
"""

import json
import math
import pathlib
import sys

OUT = pathlib.Path(__file__).with_name("scenarios") / "assembly-200.json"
GROUND, CRANK, COUPLER, ROCKER, ROD = 100.0, 30.0, 90.0, 70.0, 80.0
START = 60.0
STATIONS = [(x, y) for x in (-200, 130) for y in (-300, -150, 0, 150, 300)]
BASE_Z = 21


def loops(degrees):
    """Where the joints B, C and E are, in the station, with the crank at `degrees`. The
    rocker is on the left of the line from B to its ground pin, the slider on the left."""
    t = math.radians(degrees)
    b = (CRANK * math.cos(t), CRANK * math.sin(t))
    dx, dy = GROUND - b[0], -b[1]
    d = math.hypot(dx, dy)
    along = (COUPLER**2 - ROCKER**2 + d * d) / (2 * d)
    up = math.sqrt(COUPLER**2 - along**2)
    c = (b[0] + (dx * along - dy * up) / d, b[1] + (dy * along + dx * up) / d)
    e = (b[0] - math.sqrt(ROD**2 - b[1] ** 2), 0.0)
    return b, c, e


def turn(degrees):
    half = math.radians(degrees) / 2
    return [0, 0, math.sin(half), math.cos(half)]


def heading(a, b):
    return math.degrees(math.atan2(b[1] - a[1], b[0] - a[0]))


def rectangle(x, y, width, height):
    return {"shape": "rectangle", "center": [x, y, 0], "width": width, "height": height}


def circle(x, y, diameter):
    return {"shape": "circle", "center": [x, y, 0], "diameter": diameter}


steps = []


def step(tool, arguments, label=None, checks=(), **more):
    out = {"tool": tool, "arguments": arguments, "checks": list(checks), **more}
    if label:
        out["label"] = label
    steps.append(out)
    return len(steps)


def equals(pointer, value):
    return {"pointer": pointer, "equals": value}


def approx(pointer, value, tolerance=1e-6):
    return {"pointer": pointer, "approx": value, "tolerance": tolerance}


def part(name, outline, depth, cuts=()):
    """A profile extruded up from the Top plane, with one cut feature for each of `cuts`."""
    if steps:
        step("new_part", {})
    step("sketch", {"plane": "top", "shapes": [outline]}, name)
    step("extrude", {"sketch": "Sketch1", "depth": depth, "flip": False})
    for i, shapes in enumerate(cuts, 2):
        step("sketch", {"plane": "top", "shapes": shapes})
        step("cut", {"sketch": f"Sketch{i}", "through_all": True, "depth": depth, "flip": True})
    path = f"{{bundle}}/work/parts/{name}.dwprt"
    step("save", {"path": path}, files=[path])


HOLE = 7
CORNERS = [(x, y) for x in (-110, 170) for y in (-50, 50)]
part("crank", rectangle(CRANK / 2, 0, CRANK + 12, 12), 6, [[circle(0, 0, HOLE)], [circle(CRANK, 0, HOLE)]])
part("coupler", rectangle(COUPLER / 2, 0, COUPLER + 12, 12), 6, [[circle(0, 0, HOLE)], [circle(COUPLER, 0, HOLE)]])
part("rocker", rectangle(ROCKER / 2, 0, ROCKER + 12, 12), 6, [[circle(0, 0, HOLE)], [circle(ROCKER, 0, HOLE)]])
part("rod", rectangle(ROD / 2, 0, ROD + 12, 12), 6, [[circle(0, 0, HOLE)], [circle(ROD, 0, HOLE)]])
part("slider", rectangle(0, 0, 20, 20), 16, [[circle(0, 0, HOLE)]])
part("rail", rectangle(0, 0, 80, 8), 8)
part("short-pin", circle(0, 0, 6), 16)
part("long-pin", circle(0, 0, 6), 30)
part("washer", circle(0, 0, 12), 2, [[circle(0, 0, HOLE)]])
part("bed", rectangle(0, 0, 800, 800), 20)
part("base", rectangle(30, 0, 300, 120), 10,
     [[circle(0, 0, HOLE)], [circle(GROUND, 0, HOLE)], [circle(x, y, HOLE) for x, y in CORNERS]])

# The station: ids as the assembly gives them out, sources and components on one counter.
step("make_assembly", {}, "station", [equals("/summary/assembly/components/0/path", "2")])
STATION = "{bundle}/work/station.dwasm"
step("assembly_save", {"path": STATION}, files=[STATION])
(b, c, e) = loops(START)
d = (GROUND, 0.0)
next_id = 3
known = {}


def insert(name, x, y, z, degrees=0.0, folder="parts/", kind="dwprt"):
    global next_id
    if name not in known:
        known[name] = next_id
        next_id += 1
    at = next_id
    next_id += 1
    step("insert_component",
         {"paths": [f"{{bundle}}/work/{folder}{name}.{kind}"],
          "placement": {"translation": [x, y, z], "rotation": turn(degrees)}},
         checks=[equals("/result/inserted", str(at))])
    return at


BASE = 2
crank = insert("crank", 0, 0, 11, START)
coupler = insert("coupler", *b, 18, heading(b, c))
rocker = insert("rocker", *d, 25, heading(d, c))
rod = insert("rod", *b, 32, heading(b, e))
slider = insert("slider", *e, 14)
rail = insert("rail", -80, 16, 11)
pin_a = insert("short-pin", 0, 0, 1.5)
pin_c = insert("short-pin", *c, 17.2)
bolts = [insert("short-pin", x, y, 1.5) for x, y in CORNERS]
pin_b = insert("long-pin", *b, 10.5)
pin_d = insert("long-pin", *d, 1.5)
pin_e = insert("long-pin", *e, 12)
washers = [insert("washer", x, y, 10.5) for x, y in CORNERS]


def face(component, feature, generator):
    return {"component": component, "feature": feature, "generator": generator}


def concentric(name, a, a_cut, b, b_cut):
    step("assembly_mate_concentric",
         {"name": name, "a": face(a, f"Cut-Extrude{a_cut}", "side"), "b": face(b, f"Cut-Extrude{b_cut}", "side"),
          "alignment": "aligned"})


def above(name, a, b, gap):
    step("assembly_mate_distance",
         {"name": name, "a": face(a, "Boss-Extrude1", "end_cap"), "b": face(b, "Boss-Extrude1", "start_cap"),
          "distance": f"{gap} mm", "alignment": "opposed"})


step("assembly_mate_origin", {"name": "Ground", "component": BASE, "align_axes": True})
concentric("A", BASE, 1, crank, 1)
above("Crank height", BASE, crank, 1)
concentric("B", crank, 2, coupler, 1)
above("Coupler height", crank, coupler, 1)
concentric("C", coupler, 2, rocker, 2)
above("Rocker height", coupler, rocker, 1)
concentric("D", BASE, 2, rocker, 1)
concentric("Rod", crank, 2, rod, 1)
above("Rod height", crank, rod, 15)
concentric("E", rod, 2, slider, 1)
above("Slider height", BASE, slider, 4)
step("assembly_mate_distance",
     {"name": "Slide", "a": {"component": BASE, "plane": "Front plane"},
      "b": {"component": slider, "plane": "Front plane"}, "distance": "0 mm", "alignment": "aligned"})
held = [(rail, BASE), (pin_a, BASE), (pin_b, crank), (pin_c, rocker), (pin_d, BASE), (pin_e, slider)]
held += [(x, BASE) for x in bolts + washers]
for i, (what, to) in enumerate(held, 1):
    last = i == len(held)
    step("assembly_mate_lock", {"name": f"Lock {i}", "a": to, "b": what},
         "the crank's turn is the station's one freedom" if last else None,
         [equals("/summary/assembly/solver/remaining_dof", 1)] if last else [])
station_saved = step("assembly_save", {"path": STATION}, "20 parts", files=[STATION],
                     inspect={"station": ["doc", "info", STATION, "--json"]})

# The root: the bed on the origin, and ten stations placed on it by three mates each.
step("open", {"path": "{bundle}/work/parts/bed.dwprt"})
step("make_assembly", {}, "root", [equals("/summary/assembly/components/0/path", "2")])
ROOT = "{bundle}/work/root.dwasm"
step("assembly_save", {"path": ROOT}, files=[ROOT])
BED = 2
step("assembly_mate_origin", {"name": "Bed", "component": BED, "align_axes": True})
next_id, known = 4, {}
placed = []
for n, (x, y) in enumerate(STATIONS, 1):
    at = insert("station", x, y, BASE_Z, folder="", kind="dwasm")
    placed.append(at)
    base = f"{at}/{BASE}"
    above(f"Height {n}", BED, base, BASE_Z - 20)
    for name, plane, distance in ((f"Across {n}", "Right plane", x), (f"Along {n}", "Front plane", -y)):
        step("assembly_mate_distance",
             {"name": name, "a": {"component": BED, "plane": plane}, "b": {"component": base, "plane": plane},
              "distance": f"{distance} mm", "alignment": "aligned"})
    next_id += 3
SOLVER = "/summary/assembly/solver"
OCCURRENCES = "/summary/assembly/occurrences"


def at(station, component):
    return f"{OCCURRENCES}/{station}~1{component}"


def posed(n, degrees):
    """The two loops of station `n` with its crank at `degrees`, read off the pins at C and E."""
    x, y = STATIONS[n - 1]
    _, c, e = loops(degrees)
    out = []
    for pin, joint in ((pin_c, c), (pin_e, e)):
        out += [approx(f"{at(placed[n - 1], pin)}/world/translation/0", x + joint[0]),
                approx(f"{at(placed[n - 1], pin)}/world/translation/1", y + joint[1])]
    return out


def dof(n):
    return equals(f"{SOLVER}/remaining_dof", n)


def unchanged(number):
    pointer = "/summary/assembly/accepted_state/truth"
    return {"pointer": pointer, "same_as": {"step": number, "pointer": pointer}}


rigid = step("assembly_save", {"path": ROOT}, "ten rigid stations, each one body", [
    dof(0), equals(f"{SOLVER}/state", "solved"), equals(f"{OCCURRENCES}/{placed[0]}/flexible", False),
    *posed(1, START), *posed(10, START)], files=[ROOT])
right = {"component": BED, "plane": "Right plane"}
crank_1 = {"component": f"{placed[0]}/{crank}", "plane": "Right plane"}
drive = {"name": "Drive", "a": right, "b": crank_1, "reference": {"component": BED, "plane": "Top plane"}}
step("assembly_mate_angle", {**drive, "degrees": 90}, "a rigid station's crank cannot turn",
     [unchanged(rigid)], refused="Drive")
step("assembly_mate_distance",
     {"name": "Clash", "a": face(BED, "Boss-Extrude1", "end_cap"),
      "b": face(f"{placed[2]}/{BASE}", "Boss-Extrude1", "start_cap"), "distance": "5 mm", "alignment": "opposed"},
     "a conflict names its mates",
     [equals("/result/refused", "over_constrained"), equals("/result/mates", ["Clash", "Height 3"]),
      unchanged(rigid)], refused="over_constrained")
for n, station in enumerate(placed, 1):
    step("assembly_set_flexible", {"path": str(station), "flexible": True},
         f"station {n} flexible: its crank turns", [dof(n), equals(f"{OCCURRENCES}/{station}/flexible", True)])
step("assembly_mate_angle", {**drive, "degrees": START}, "a root mate on a part inside a station", [dof(9)])
for degrees in (150, -120, -30, 100, 150):
    step("assembly_edit_mate", {"mate": "Drive", "degrees": degrees}, f"crank 1 to {degrees} degrees",
         [dof(9), *posed(1, degrees), *posed(2, START)])
driven = len(steps)
step("assembly_set_flexible", {"path": str(placed[0]), "flexible": False},
     "rigid, the crank is back at 60 degrees, which the drive forbids", [unchanged(driven)], refused="Drive")
step("assembly_drag",
     {"path": f"{placed[1]}/{crank}", "placement": {"translation": [0, 0, 11], "rotation": turn(-80)}},
     "dragging the crank of station 2 turns its two loops only", [dof(9), *posed(1, 150), *posed(2, -80)])
step("undo", {}, checks=posed(2, START))
step("redo", {}, checks=posed(2, -80))
step("assembly_set_flexible", {"path": str(placed[2]), "flexible": False}, "station 3 rigid again",
     [dof(8), *posed(3, START)])
step("assembly_delete_mate", {"mate": "Across 3"}, checks=[dof(9)])
x3, y3 = STATIONS[2]
step("assembly_drag",
     {"path": f"{placed[2]}/{crank}", "placement": {"translation": [-7, 0, 11], "rotation": turn(START)}},
     "dragging a part of a rigid station moves the station",
     [approx(f"{at(placed[2], part)}/world/translation/0", x3 - 7 + x, 1e-9)
      for part, x in ((BASE, 0), (crank, 0), (pin_c, c[0]), (washers[3], CORNERS[3][0]))])
saved = step("assembly_save", {"path": ROOT}, checks=[dof(9)], files=[ROOT],
             inspect={"station": ["doc", "info", STATION, "--json"]})
steps[-1]["checks"].append({"pointer": "/inspect/station/revision",
                            "same_as": {"step": station_saved, "pointer": "/inspect/station/revision"}})
step("open", {"path": ROOT}, "both modes and every pose come back",
     [unchanged(saved), dof(9), equals(f"{OCCURRENCES}/{placed[0]}/flexible", True),
      equals(f"{OCCURRENCES}/{placed[2]}/flexible", False), *posed(1, 150), *posed(2, -80)])
step("assembly_check_interference", {"chord_mm": 0.1}, "all 201 parts",
     [equals("/result/report/complete", True), {"pointer": "/result/report/parts", "length": 201},
      equals("/result/report/pairs", 201 * 200 // 2), equals("/result/report/clear", 201 * 200 // 2)])

scenario = {"format": "soliddraft-scenario/1", "name": "assembly-200", "folders": ["work/parts"],
            "max_work": 20000000, "steps": steps}
text = json.dumps(scenario, indent=2) + "\n"
if "--check" in sys.argv[1:]:
    if OUT.read_text() != text:
        sys.exit(f"{OUT} is not what this script writes; run it again")
else:
    OUT.write_text(text)
    print(f"{OUT}: {len(steps)} steps")
