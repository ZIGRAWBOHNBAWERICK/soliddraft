#!/usr/bin/env python3
"""Reads an interactive 3D PDF as its bytes say and checks what is in it.

usage: check-pdf3d.py <file.pdf> <expected.json>
       check-pdf3d.py <file.pdf> --print
       check-pdf3d.py <file.pdf> --svg <directory>

No PDF or U3D library stands between: the check parses the PDF's objects and the U3D
stream's blocks (ECMA-363) itself, so it does not trust the program that wrote the file to
say what it wrote. It reads:

- the PDF: its cross-reference table against the objects, the 3D annotation, the U3D
  stream and its stated length, and each view: name, camera, projection and the nodes it
  shows and hides;
- the U3D stream: the header's unit (metres per unit of the model) and its stated sizes,
  each node with its mesh, and each mesh's positions and triangles;
- the part: its triangle count, its bounds, and whether its triangles close a volume;
- each callout: the view that shows it, the point its leader ends on, whether that point
  is on the part, and whether its lettering lies on a sheet square to its view's line of
  sight and in front of the whole part as that view sees it.

An expectation is what `--print` writes, reviewed. A callout may add `on`, the face its
leader must end on: {"cylinder": {"through": [x, y, z], "along": [x, y, z], "radius": r}}
or {"plane": {"through": [x, y, z], "normal": [x, y, z]}}. So a view that promises the
bore's callouts is checked against the bore's own wall, not against a count.

`--svg` draws each view from the file's own bytes, for a person to look at. It is no
substitute for opening the file in a reader that shows 3D PDF.

Two things are checked because Adobe Acrobat Reader DC would not show the P1 bracket
without them, though ISO 32000-1 and ECMA-363 read as if it should: a perspective view
states its scaling (/PS), or the model never activates, and a shader comes before the
material it names, or the part and the callouts are drawn in the reader's own grey.

This checker belongs to CI. The application never runs it.
"""

import json
import math
import re
import struct
import sys

HEADER, CHAIN, NODE, MESH, BASE_MESH = 0x00443355, 0xFFFFFF14, 0xFFFFFF22, 0xFFFFFF31, 0xFFFFFF3B
SHADER, MATERIAL = 0xFFFFFF53, 0xFFFFFF54


def fail(message):
    raise SystemExit(message)


def number(value, places=3):
    return round(value, places) + 0.0


def text_string(hexadecimal):
    """A PDF text string written as UTF-16BE with its byte order mark, in hexadecimal."""
    raw = bytes.fromhex(hexadecimal)
    if raw[:2] != b"\xfe\xff":
        fail(f"a name is not UTF-16BE with a byte order mark: {hexadecimal[:20]}")
    return raw[2:].decode("utf-16-be")


def pdf_objects(data):
    """Each object's body by number, after checking the cross-reference table against them."""
    found = {int(match.group(1)): match.start() for match in re.finditer(rb"(?m)^(\d+) 0 obj\n", data)}
    start = int(re.search(rb"startxref\n(\d+)\n%%EOF\n$", data).group(1))
    if not data[start:].startswith(b"xref\n"):
        fail("startxref does not point at the cross-reference table")
    lines = data[start:].split(b"\n")
    count = int(lines[1].split()[1])
    for index in range(1, count):
        offset = int(lines[2 + index].split()[0])
        if found.get(index) != offset:
            fail(f"object {index} is not at the offset its cross-reference entry gives")
    order = sorted(found.items(), key=lambda item: item[1])
    bodies = {}
    for position, (index, offset) in enumerate(order):
        end = order[position + 1][1] if position + 1 < len(order) else start
        bodies[index] = data[offset:end]
    return bodies


def read_pdf(data):
    if not data.startswith(b"%PDF-1.7\n"):
        fail("not a PDF 1.7 file")
    bodies = pdf_objects(data)
    annotation = next((body for body in bodies.values() if b"/Subtype /3D " in body and b"/Type /Annot" in body), None)
    if annotation is None:
        fail("no 3D annotation")
    stream_number = int(re.search(rb"/3DD (\d+) 0 R", annotation).group(1))
    default_view = int(re.search(rb"/3DV (\d+)", annotation).group(1))
    stream = bodies[stream_number]
    dictionary, _, rest = stream.partition(b"stream\n")
    if b"/Type /3D " not in dictionary or b"/Subtype /U3D" not in dictionary:
        fail("the 3D stream is not U3D")
    length_number = int(re.search(rb"/Length (\d+) 0 R", dictionary).group(1))
    length = int(bodies[length_number].split(b"\n")[1])
    if not rest[length:].startswith(b"\nendstream"):
        fail("the U3D stream is not as long as the file says")
    views = []
    for part in dictionary.split(b"<< /Type /3DView")[1:]:
        name = text_string(re.search(rb"/XN <([0-9A-F]+)>", part).group(1).decode())
        matrix = [float(x) for x in re.search(rb"/C2W \[([^\]]+)\]", part).group(1).split()]
        projection = re.search(rb"/P << /Type /3DProjection /Subtype /(\w)", part).group(1).decode()
        view = {
            "name": name,
            "right": matrix[0:3], "up": matrix[3:6], "direction": matrix[6:9], "eye": matrix[9:12],
            "orbit": float(re.search(rb"/CO ([-0-9.e]+)", part).group(1)),
            "projection": {"P": "perspective", "O": "parallel"}[projection],
            "nodes": {text_string(node.group(1).decode()): node.group(2) == b"true"
                      for node in re.finditer(rb"/Type /3DNode /N <([0-9A-F]+)> /V (true|false)", part)},
        }
        if projection == "P":
            if b"/PS /Min" not in part:
                fail(f"{name}: a perspective view does not state its scaling, so Acrobat will not activate the model")
            view["fov_degrees"] = float(re.search(rb"/FOV ([-0-9.e]+)", part).group(1))
        else:
            if b"/OB /Min" not in part:
                fail(f"{name}: a parallel view is not bound to the lesser side of the annotation")
            view["height"] = 1.0 / float(re.search(rb"/OS ([-0-9.e]+)", part).group(1))
        views.append(view)
    return views, default_view, rest[:length]


class Reader:
    def __init__(self, data, at=0):
        self.data, self.at = data, at

    def take(self, form):
        values = struct.unpack_from("<" + form, self.data, self.at)
        self.at += struct.calcsize("<" + form)
        return values if len(values) > 1 else values[0]

    def string(self):
        length = self.take("H")
        text = self.data[self.at:self.at + length].decode("utf-8")
        self.at += length
        return text


def blocks(data, start, end):
    """Each block between two offsets as (type, offset of its data, data size)."""
    at = start
    while at < end:
        if at + 12 > end:
            fail("the U3D blocks do not end where their sizes say")
        kind, size, metadata = struct.unpack_from("<III", data, at)
        yield kind, at + 12, size
        at += 12 + (size + 3) // 4 * 4 + (metadata + 3) // 4 * 4
    if at != end:
        fail("the U3D blocks do not end where their sizes say")


def read_u3d(data):
    kinds = list(blocks(data, 0, len(data)))
    kind, at, _ = kinds[0]
    if kind != HEADER:
        fail("the U3D stream does not start with a file header")
    reader = Reader(data, at)
    reader.take("hh")
    profile, declarations, size, encoding = reader.take("I"), reader.take("I"), reader.take("Q"), reader.take("I")
    units = reader.take("d")
    if size != len(data):
        fail(f"the U3D header says {size} bytes and the stream has {len(data)}")
    if encoding != 106 or not profile & 8:
        fail("the U3D stream is not UTF-8 with no compression")
    nodes, declared, meshes, shaded = {}, {}, {}, set()
    for kind, at, size in kinds[1:]:
        continuation = at - 12 >= declarations
        if kind == SHADER:
            reader = Reader(data, at)
            reader.string()
            reader.take("If5I")
            shaded.add(reader.string())
        elif kind == MATERIAL:
            name = Reader(data, at).string()
            if name not in shaded:
                fail(f"material {name} comes before the shader that names it, so Acrobat leaves it out")
        elif kind == CHAIN:
            if continuation:
                fail("a declaration lies after the declarations the header counts")
            reader = Reader(data, at)
            reader.string()
            reader.take("II")
            reader.at = at + (reader.at - at + 3) // 4 * 4
            reader.take("I")
            for inner, inner_at, _ in blocks(data, reader.at, at + size):
                inner_reader = Reader(data, inner_at)
                if inner == NODE:
                    name = inner_reader.string()
                    parents = inner_reader.take("I")
                    for _ in range(parents):
                        inner_reader.string()
                        inner_reader.take("16f")
                    nodes[name] = {"mesh": inner_reader.string(), "sides": inner_reader.take("I")}
                elif inner == MESH:
                    name = inner_reader.string()
                    inner_reader.take("II")
                    declared[name] = inner_reader.take("II")
        elif kind == BASE_MESH:
            if not continuation:
                fail("mesh data lies among the declarations")
            reader = Reader(data, at)
            name = reader.string()
            _, faces, positions, normals, *_ = reader.take("7I")
            if declared.get(name) != (faces, positions):
                fail(f"mesh {name} does not have the faces and positions it declares")
            points = [reader.take("3f") for _ in range(positions)]
            reader.at += 12 * normals
            triangles = []
            for _ in range(faces):
                fields = reader.take("7I")
                triangles.append((fields[1], fields[3], fields[5]))
            if reader.at != at + size or any(index >= positions for triangle in triangles for index in triangle):
                fail(f"mesh {name} is not as long as it says, or names a position it does not have")
            meshes[name] = (points, triangles)
    for name, node in nodes.items():
        if node["mesh"] not in meshes:
            fail(f"node {name} has no mesh")
    return units, nodes, meshes


def sub(a, b):
    return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]


def dot(a, b):
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def distance_to_triangle(p, a, b, c):
    """The distance from a point to a triangle (Ericson, Real-Time Collision Detection 5.1.5)."""
    ab, ac, ap = sub(b, a), sub(c, a), sub(p, a)
    d1, d2 = dot(ab, ap), dot(ac, ap)
    if d1 <= 0 and d2 <= 0:
        return math.dist(p, a)
    bp = sub(p, b)
    d3, d4 = dot(ab, bp), dot(ac, bp)
    if d3 >= 0 and d4 <= d3:
        return math.dist(p, b)
    vc = d1 * d4 - d3 * d2
    if vc <= 0 and d1 >= 0 and d3 <= 0:
        v = d1 / (d1 - d3)
        return math.dist(p, [a[i] + v * ab[i] for i in range(3)])
    cp = sub(p, c)
    d5, d6 = dot(ab, cp), dot(ac, cp)
    if d6 >= 0 and d5 <= d6:
        return math.dist(p, c)
    vb = d5 * d2 - d1 * d6
    if vb <= 0 and d2 >= 0 and d6 <= 0:
        w = d2 / (d2 - d6)
        return math.dist(p, [a[i] + w * ac[i] for i in range(3)])
    va = d3 * d6 - d5 * d4
    if va <= 0 and d4 - d3 >= 0 and d5 - d6 >= 0:
        w = (d4 - d3) / ((d4 - d3) + (d5 - d6))
        return math.dist(p, [b[i] + w * (c[i] - b[i]) for i in range(3)])
    denominator = 1.0 / (va + vb + vc)
    v, w = vb * denominator, vc * denominator
    return math.dist(p, [a[i] + ab[i] * v + ac[i] * w for i in range(3)])


def closed(points, triangles):
    """Whether every edge of the mesh is shared by two triangles that run it opposite ways."""
    welded = {}
    index = [welded.setdefault(tuple(round(x, 5) for x in point), len(welded)) for point in points]
    edges = {}
    for triangle in triangles:
        corners = [index[i] for i in triangle]
        for a, b in zip(corners, corners[1:] + corners[:1]):
            edges[(a, b)] = edges.get((a, b), 0) + 1
    return all(count == 1 and edges.get((b, a)) == 1 for (a, b), count in edges.items())


def inspect(path):
    with open(path, "rb") as file:
        data = file.read()
    views, default_view, u3d = read_pdf(data)
    units, nodes, meshes = read_u3d(u3d)
    part = next((name for name, node in nodes.items() if node["sides"] == 1), None)
    if part is None:
        fail("no node is the part")
    points, triangles = meshes[nodes[part]["mesh"]]
    low = [min(point[i] for point in points) for i in range(3)]
    high = [max(point[i] for point in points) for i in range(3)]
    out = {
        "pdf": {"version": "1.7", "annotation": "3D", "stream": "U3D", "opens_on": views[default_view]["name"]},
        "metres_per_unit": units,
        "part": {
            "node": part,
            "triangles": len(triangles),
            "bounds": [[number(x) for x in low], [number(x) for x in high]],
            "closed": closed(points, triangles),
        },
        "views": [],
        "callouts": [],
    }
    for view in views:
        for axis in ("right", "up", "direction"):
            if abs(dot(view[axis], view[axis]) - 1) > 1e-9:
                fail(f"{view['name']}: its camera's {axis} is not a unit direction")
        if max(abs(dot(view["right"], view["up"])), abs(dot(view["up"], view["direction"]))) > 1e-9:
            fail(f"{view['name']}: its camera's axes are not square")
        if sorted(view["nodes"]) != sorted(name for name in nodes if name != part):
            fail(f"{view['name']}: it does not say of every callout whether it is shown")
        listed = {"name": view["name"], "projection": view["projection"],
                  "eye": [number(x) for x in view["eye"]],
                  "direction": [number(x, 6) for x in view["direction"]],
                  "up": [number(x, 6) for x in view["up"]],
                  "shows": [name for name, shown in view["nodes"].items() if shown]}
        if view["projection"] == "perspective":
            listed["fov_degrees"] = number(view["fov_degrees"])
        else:
            listed["height"] = number(view["height"])
        out["views"].append(listed)
    for name, node in nodes.items():
        if name == part:
            continue
        shown_in = [view for view in views if view["nodes"][name]]
        if len(shown_in) != 1:
            fail(f"{name}: {len(shown_in)} views show it, not one")
        view = shown_in[0]
        ink, _ = meshes[node["mesh"]]
        # The first two positions straddle the point the leader ends on.
        anchor = [(ink[0][i] + ink[1][i]) / 2 for i in range(3)]
        on_part = min(distance_to_triangle(anchor, *(points[i] for i in triangle)) for triangle in triangles)
        # The lettering: every position past the leader's four lies on one sheet.
        depth = [dot(sub(point, view["eye"]), view["direction"]) for point in ink[4:]]
        nearest = min(dot(sub(point, view["eye"]), view["direction"]) for point in points)
        out["callouts"].append({
            "name": name,
            "view": view["name"],
            "sides": node["sides"],
            "leader_ends_at": [number(x) for x in anchor],
            "on_the_part": on_part < 2e-3,
            "lettering_on_one_sheet": max(depth) - min(depth) < 1e-2,
            "lettering_in_front_of_the_part": max(depth) < nearest,
        })
    return out, (views, nodes, meshes, part)


def on_face(point, face):
    """Whether a point is on the face an expectation names, to a micrometre or two."""
    if "cylinder" in face:
        cylinder = face["cylinder"]
        along = cylinder["along"]
        offset = sub(point, cylinder["through"])
        radial = sub(offset, [dot(offset, along) * x for x in along])
        return abs(math.sqrt(dot(radial, radial)) - cylinder["radius"]) < 2e-3
    plane = face["plane"]
    return abs(dot(sub(point, plane["through"]), plane["normal"])) < 2e-3


def svg(view, nodes, meshes, part, size=900):
    """One view drawn from the file's own meshes: the part shaded, the callouts in ink."""
    def seen(point):
        offset = sub(point, view["eye"])
        depth = dot(offset, view["direction"])
        if view["projection"] == "perspective":
            scale = size / 2 / (depth * math.tan(math.radians(view["fov_degrees"]) / 2))
        else:
            scale = size / view["height"]
        return size / 2 + dot(offset, view["right"]) * scale, size / 2 - dot(offset, view["up"]) * scale, depth

    light = [0.3, -0.5, 0.8]
    norm = math.sqrt(dot(light, light))
    drawn = []
    points, triangles = meshes[nodes[part]["mesh"]]
    for triangle in triangles:
        a, b, c = (points[i] for i in triangle)
        normal = cross(sub(b, a), sub(c, a))
        length = math.sqrt(dot(normal, normal)) or 1.0
        if dot(normal, view["direction"]) >= 0:
            continue
        shade = 0.45 + 0.5 * max(0.0, dot(normal, light) / length / norm)
        colour = "#%02x%02x%02x" % tuple(int(255 * min(1.0, shade * part_colour)) for part_colour in (0.62, 0.74, 0.9))
        corners = [seen(point) for point in (a, b, c)]
        drawn.append((max(corner[2] for corner in corners), corners, colour))
    for name, node in nodes.items():
        if name == part or not view["nodes"][name]:
            continue
        ink, ribbons = meshes[node["mesh"]]
        for triangle in ribbons:
            corners = [seen(ink[i]) for i in triangle]
            drawn.append((max(corner[2] for corner in corners), corners, "#101440"))
    drawn.sort(key=lambda item: -item[0])
    lines = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 {size} {size}">',
             f'<rect width="{size}" height="{size}" fill="#f4f5f8"/>']
    for _, corners, colour in drawn:
        path = " ".join(f"{x:.2f},{y:.2f}" for x, y, _ in corners)
        lines.append(f'<polygon points="{path}" fill="{colour}" stroke="{colour}" stroke-width="0.4"/>')
    lines.append("</svg>")
    return "\n".join(lines) + "\n"


def main(arguments):
    if len(arguments) not in (2, 3):
        raise SystemExit(__doc__)
    found, (views, nodes, meshes, part) = inspect(arguments[0])
    if arguments[1] == "--print":
        json.dump(found, sys.stdout, indent=1, ensure_ascii=False)
        print()
        return
    if arguments[1] == "--svg":
        for index, view in enumerate(views):
            with open(f"{arguments[2]}/view-{index + 1}.svg", "w", encoding="utf-8") as file:
                file.write(svg(view, nodes, meshes, part))
        return
    with open(arguments[1], encoding="utf-8") as file:
        expected = json.load(file)
    failures = []
    faces = {callout["name"]: callout.pop("on") for callout in expected["callouts"] if "on" in callout}
    for key in ("pdf", "metres_per_unit", "part", "views", "callouts"):
        if found[key] != expected.get(key):
            failures.append(key)
            print(f"{key}: the file has", json.dumps(found[key], ensure_ascii=False))
            print(f"{key}: expected    ", json.dumps(expected.get(key), ensure_ascii=False))
    for callout in found["callouts"]:
        if not (callout["on_the_part"] and callout["lettering_on_one_sheet"] and callout["lettering_in_front_of_the_part"]):
            failures.append(f"{callout['name']} is not drawn as a callout must be")
        face = faces.get(callout["name"])
        if face is not None and not on_face(callout["leader_ends_at"], face):
            failures.append(f"the leader of {callout['name']} does not end on {json.dumps(face)}")
    if failures:
        raise SystemExit(f"{arguments[0]}: " + "; ".join(failures))
    print(f"{arguments[0]}: a PDF 1.7 with a U3D model in millimetres, {found['part']['triangles']} triangles, "
          f"{len(found['views'])} views and {len(found['callouts'])} callouts, {len(faces)} of them on the faces named")


if __name__ == "__main__":
    main(sys.argv[1:])
