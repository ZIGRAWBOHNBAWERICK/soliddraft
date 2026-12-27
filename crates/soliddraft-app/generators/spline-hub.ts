version(1);
// The hub of a straight-sided splined shaft that slides in it: ISO 14.
const bore = size("bore", 26, { choices: [23, 26, 28, 32, 36, 42, 46, 52, 56, 62], label: "Inside diameter" });
const series = size("series", 1, { choices: [1, 2], label: "Series, 1 light or 2 medium" });
const length = size("length", 40, { min: 5, max: 500, label: "Length" });
const wall = size("wall", 9, { min: 2, max: 100, label: "Wall outside the splines" });

// The number of splines, the outside diameter in the light and in the medium series and the
// width of a spline, by bore: ISO 14. Every number agrees in the standard's own sample pages
// (ISO 14:1978 and 1982, iTeh) and in RoyMech.
const splined: Record<number, [number, number, number, number]> = {
  23: [6, 26, 28, 6],
  26: [6, 30, 32, 6],
  28: [6, 32, 34, 7],
  32: [8, 36, 38, 6],
  36: [8, 40, 42, 7],
  42: [8, 46, 48, 8],
  46: [8, 50, 54, 9],
  52: [8, 58, 60, 10],
  56: [8, 62, 65, 10],
  62: [8, 68, 72, 12],
};
const [splines, light, medium, key] = splined[bore]!;
const major = series === 1 ? light : medium;
// What a table by ranges gives for a dimension: each range is said by its upper end.
const by = (across: number, ranges: [number, number][]) => ranges.find(([upTo]) => across <= upTo)![1];

// The middle of each tolerance of ISO 286: the bore H7, the outside H10 and the slots H9. H7
// and H9 agree in the tables of Machining Charts and cncvia, H10 in those of cncvia and RoyMech.
const d = bore + by(bore, [[30, 0.0105], [50, 0.0125], [80, 0.015]]);
const D = major + by(major, [[30, 0.042], [50, 0.05], [80, 0.06]]);
const w = key + by(key, [[6, 0.015], [10, 0.018], [18, 0.0215]]);

part.start_over({
  name: "Splined hub",
  size: `${splines} x ${bore} x ${major}, ${length} long, ${major + 2 * wall} outside`,
});

// The outline, counter-clockwise: each spline's two flanks and its top, then the root to the next.
const point = (across: number, radius: number, turn: number) => {
  const along = Math.sqrt(radius * radius - across * across);
  return {
    u: along * Math.cos(turn) - across * Math.sin(turn),
    v: along * Math.sin(turn) + across * Math.cos(turn),
  };
};
const flanks = Array.from({ length: splines }, (_, i) => {
  const turn = (2 * Math.PI * i) / splines;
  return [point(-w / 2, d / 2, turn), point(-w / 2, D / 2, turn), point(w / 2, D / 2, turn), point(w / 2, d / 2, turn)];
});
const center = { u: 0, v: 0 };
// A face is named by the number of the curve it comes from, so each number says the same thing
// at every size: 1 is the outside, and spline s has 100 * (s + 1) and on: its two flanks, its top and the root
// after it.
const outline = flanks.flatMap(([a, b, c, e], i) =>
  [
    { type: "line", a, b },
    { type: "arc", center, start: b, end: c },
    { type: "line", a: c, b: e },
    { type: "arc", center, start: e, end: flanks[(i + 1) % splines]![0] },
  ].map((kind, piece) => ({ id: 100 * (i + 1) + 1 + piece, kind })),
);
part.draw({
  plane: "top",
  entities: [...outline, { id: 1, kind: { type: "circle", center, radius: major / 2 + wall } }],
});
part.rename({ feature: part.extrude({ sketch: "previous", depth: length, flip: false }).feature!, name: "Hub" });
