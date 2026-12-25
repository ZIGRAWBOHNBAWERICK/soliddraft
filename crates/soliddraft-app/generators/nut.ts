version(1);
// A hexagon nut, style 1: ISO 4032. Its thread is a tapped hole with the coarse pitch.
const diameter = size("diameter", 8, { choices: [3, 4, 5, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24], label: "Thread size" });

// The width across the flats (ISO 272) and the height, by thread size. Both numbers of every
// size agree in two tables of ISO 4032: fasten.it and RoyMech; for M3 and M4, which RoyMech
// leaves out, fasten.it and TorqBolt.
const nuts: Record<number, [number, number]> = {
  3: [5.5, 2.4],
  4: [7, 3.2],
  5: [8, 4.7],
  6: [10, 5.2],
  8: [13, 6.8],
  10: [16, 8.4],
  12: [18, 10.8],
  14: [21, 12.8],
  16: [24, 14.8],
  18: [27, 15.8],
  20: [30, 18],
  22: [34, 19.4],
  24: [36, 21.5],
};
const [flats, height] = nuts[diameter]!;

part.start_over({ name: "Hexagon nut", size: `M${diameter}` });

// Both faces are chamfered: the nut is what a hexagon and two cones of 30 degrees share.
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
const fall = (outside - flat) * Math.tan(Math.PI / 6);
const meridian = [
  { u: 0, v: 0 },
  { u: flat, v: 0 },
  { u: outside, v: fall },
  { u: outside, v: height - fall },
  { u: flat, v: height },
  { u: 0, v: height },
];
part.draw({
  plane: "front",
  entities: meridian.map((a, i) => ({ id: i + 1, kind: { type: "line", a, b: meridian[(i + 1) % 6] } })),
});
const cones = part.revolve({
  sketch: "previous",
  axis_origin: [0, 0, 0],
  axis_direction: [0, 0, 1],
  angle_deg: 360,
  merge: false,
});
part.rename({ feature: cones.feature!, name: "Chamfer cones" });
part.rename({
  feature: part.combine({ body: "Hexagon", with: "Chamfer cones", operation: "common" }).feature!,
  name: "Nut",
});

part.hole({ face: part.face({ side: "top", surface: "plane" }), points: [[0, 0, height]], thread: { size: diameter } });
