// The agreed plastic housing: 100 x 60 x 25 with a 2 mm wall, open at the parting plane.
const draft = size("draft", 1, { min: 0.5, max: 5, label: "Draft" });
const wall = size("wall", 2, { min: 1, max: 5, label: "Wall" });
part.parting_plane({ plane: "top", draft, wall });

const uv = (u: number, v: number) => ({ u, v });
/** A rounded rectangle on the parting plane, as an outline of lines and arcs. */
function outline(length: number, width: number, r: number) {
  const [x, y] = [length / 2, width / 2];
  const line = (a: object, b: object) => ({ tool: "add", kind: { type: "line", a, b }, construction: false });
  const arc = (center: object, start: object, end: object) =>
    ({ tool: "add", kind: { type: "arc", center, start, end }, construction: false });
  const operations = [
    line(uv(r - x, -y), uv(x - r, -y)),
    arc(uv(x - r, r - y), uv(x - r, -y), uv(x, r - y)),
    line(uv(x, r - y), uv(x, y - r)),
    arc(uv(x - r, y - r), uv(x, y - r), uv(x - r, y)),
    line(uv(x - r, y), uv(r - x, y)),
    arc(uv(r - x, y - r), uv(r - x, y), uv(-x, y - r)),
    line(uv(-x, y - r), uv(-x, r - y)),
    arc(uv(r - x, r - y), uv(-x, r - y), uv(r - x, -y)),
  ];
  return part.sketch_geometry({ plane: "Parting-Plane1", operations }).feature!;
}

// Both walls take their slope from the part's draft, so they follow it when it changes.
part.extrude({ sketch: outline(100, 60, 6), depth: 25, flip: false, taper: draft });
part.drive({ feature: "Boss-Extrude1", parameter: "taper", expression: "=PartingPlane1.Draft" });
part.cut({ sketch: outline(100 - 2 * wall, 60 - 2 * wall, 6 - wall), depth: 25 - wall, flip: true, through_all: false, taper: draft });
part.drive({ feature: "Cut-Extrude1", parameter: "taper", expression: "=PartingPlane1.Draft" });

const floor = part.face({ feature: "Cut-Extrude1", side: "bottom" });
const points = [[40, 20], [-40, 20], [-40, -20], [40, -20]];
part.boss({ start: floor, points, diameter: 6, height: 15, hole_diameter: 2.5, hole_depth: 12 });
part.rib({ start: floor, from: [0, -20], to: [0, 20], height: 12 });

const check = part.draft_check({});
print(`${check.passed} of ${check.sloped_faces} sloped faces have ${check.angle} degrees`);
