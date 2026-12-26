version(1);
// A hexagon head screw, threaded up to its head: ISO 4017, product grade A.
// The thread is a mark on the plain shank, as in a tapped hole.
const diameter = size("diameter", 8, { choices: [3, 4, 5, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24], label: "Thread size" });
const length = size("length", 30, { min: 4, max: 200, label: "Length" });

// The width across the flats and the height of the head, by thread size. Every number of every
// size agrees in two tables of ISO 4017: LZ Engineering's and SpecVise's.
const heads: Record<number, [number, number]> = {
  3: [5.5, 2],
  4: [7, 2.8],
  5: [8, 3.5],
  6: [10, 4],
  8: [13, 5.3],
  10: [16, 6.4],
  12: [18, 7.5],
  14: [21, 8.8],
  16: [24, 10],
  18: [27, 11.5],
  20: [30, 12.5],
  22: [34, 14],
  24: [36, 15],
};
const [flats, height] = heads[diameter]!;

part.start_over({ name: "Hexagon head screw", size: `M${diameter} x ${length}` });

// The head is what a hexagon and a cone of 30 degrees have in common.
const corners = [0, 1, 2, 3, 4, 5].map((i) => ({
  u: (flats / Math.sqrt(3)) * Math.cos((i * Math.PI) / 3),
  v: (flats / Math.sqrt(3)) * Math.sin((i * Math.PI) / 3),
}));
part.draw({
  plane: "top",
  entities: corners.map((a, i) => ({ id: i + 1, kind: { type: "line", a, b: corners[(i + 1) % 6] } })),
});
part.rename({ feature: part.extrude({ sketch: "previous", depth: height, flip: false }).feature!, name: "Hexagon" });

const flat = (0.95 * flats) / 2;
const outside = 0.6 * flats;
const meridian = [
  { u: 0, v: 0 },
  { u: outside, v: 0 },
  { u: outside, v: height - (outside - flat) * Math.tan(Math.PI / 6) },
  { u: flat, v: height },
  { u: 0, v: height },
];
part.draw({
  plane: "front",
  entities: meridian.map((a, i) => ({ id: i + 1, kind: { type: "line", a, b: meridian[(i + 1) % 5] } })),
});
const cone = part.revolve({
  sketch: "previous",
  axis_origin: [0, 0, 0],
  axis_direction: [0, 0, 1],
  angle_deg: 360,
  merge: false,
});
part.rename({ feature: cone.feature!, name: "Chamfer cone" });
part.rename({
  feature: part.combine({ body: "Hexagon", with: "Chamfer cone", operation: "common" }).feature!,
  name: "Head",
});

part.sketch({ plane: "top", shapes: [{ shape: "circle", center: [0, 0], diameter }] });
part.rename({ feature: part.extrude({ sketch: "previous", depth: length, flip: true }).feature!, name: "Shank" });
part.thread({ edge: part.edge({ feature: "Shank", side: "bottom", curve: "circle" }), size: diameter });
