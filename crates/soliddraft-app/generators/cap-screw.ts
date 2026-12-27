version(1);
// A hexagon socket head cap screw, threaded up to its head: ISO 4762.
// The thread is a mark on the plain shank, as in a tapped hole.
const diameter = size("diameter", 8, { choices: [3, 4, 5, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24], label: "Thread size" });
const length = size("length", 30, { min: 4, max: 200, label: "Length" });

// The width and the height of the head, the width across the socket's flats and its depth, by
// thread size. Every number agrees in the tables of fasten.it, Westfield Fasteners and TR
// Fastenings; M18 and M22, which ISO 4762 leaves out, are TR Fastenings' for DIN 912.
const heads: Record<number, [number, number, number, number]> = {
  3: [5.5, 3, 2.5, 1.3],
  4: [7, 4, 3, 2],
  5: [8.5, 5, 4, 2.5],
  6: [10, 6, 5, 3],
  8: [13, 8, 6, 4],
  10: [16, 10, 8, 5],
  12: [18, 12, 10, 6],
  14: [21, 14, 12, 7],
  16: [24, 16, 14, 8],
  18: [27, 18, 14, 9],
  20: [30, 20, 17, 10],
  22: [33, 22, 17, 11],
  24: [36, 24, 19, 12],
};
const [across, height, key, deep] = heads[diameter]!;

part.start_over({ name: "Socket head screw", size: `M${diameter} x ${length}` });
part.sketch({ plane: "top", shapes: [{ shape: "circle", center: [0, 0], diameter: across }] });
part.rename({ feature: part.extrude({ sketch: "previous", depth: height, flip: false }).feature!, name: "Head" });

const corners = [0, 1, 2, 3, 4, 5].map((i) => ({
  u: (key / Math.sqrt(3)) * Math.cos((i * Math.PI) / 3),
  v: (key / Math.sqrt(3)) * Math.sin((i * Math.PI) / 3),
}));
part.draw({
  plane: part.face({ feature: "Head", side: "top", surface: "plane" }),
  entities: corners.map((a, i) => ({ id: i + 1, kind: { type: "line", a, b: corners[(i + 1) % 6] } })),
});
part.rename({
  feature: part.cut({ sketch: "previous", through_all: false, depth: deep, flip: false }).feature!,
  name: "Socket",
});

part.sketch({ plane: "top", shapes: [{ shape: "circle", center: [0, 0], diameter }] });
part.rename({ feature: part.extrude({ sketch: "previous", depth: length, flip: true }).feature!, name: "Shank" });
part.thread({ edge: part.edge({ feature: "Shank", side: "bottom", curve: "circle" }), size: diameter });
