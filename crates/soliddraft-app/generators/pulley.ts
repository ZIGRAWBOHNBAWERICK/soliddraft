version(1);
// A pulley for an XL timing belt, pitch 5.08: ISO 19347. Its grooves are those the standard's
// generating tool rack cuts as it rolls round the pulley.
const teeth = size("teeth", 20, { min: 10, max: 72, label: "Teeth" });
const width = size("width", 11, { min: 5, max: 200, label: "Width" });
const bore = size("bore", 8, { min: 0, max: 200, label: "Bore, 0 for none" });
if (!Number.isInteger(teeth)) throw new Error("A pulley has a whole number of teeth.");

// The generating tool rack for XL from 10 teeth on (ISO 5294, which ISO 19347 took over):
// flank angle, depth, width at the tip, the two corner radii, and how far the belt's pitch line
// stands outside the pulley. Every number agrees in IS 11507 (India's copy of ISO 5294), in
// Misumi's extract of JIS B 1856 and in York's table.
const pitch = 5.08;
const flank = (25 * Math.PI) / 180;
const depth = 1.4;
const tip = 1.27;
const tipRound = 0.61;
const rootRound = 0.61;
const line = 0.254;

const radius = (teeth * pitch) / (2 * Math.PI);
const outside = radius - line;
const most = 2 * (outside - depth - 1);
if (bore > most) throw new Error(`The bore can be at most ${(Math.floor(most * 10) / 10).toFixed(1)} here, so that metal stays under the grooves.`);

// The rack at a groove's middle: u runs along it and h from the belt's pitch line towards the
// axis. It touches the pulley's pitch circle after rolling s, where each of its points is at
// right angles to the line from that touching point.
type Point = [number, number];
const [s, c, t] = [Math.sin(flank), Math.cos(flank), Math.tan(flank)];
const half = (h: number) => tip / 2 + (line + depth - h) * t;
const cut = (rolled: number, u: number, h: number): Point => {
  const turn = rolled / radius;
  const [x, y] = [radius - h, u - rolled];
  return [x * Math.cos(turn) - y * Math.sin(turn), x * Math.sin(turn) + y * Math.cos(turn)];
};
// The corner of the rack's tip and the corner at its root, each by the centre of its round.
const low = { h: line + depth - tipRound, u: 0 };
low.u = half(low.h) - tipRound / c;
const high = { h: line + rootRound, u: 0 };
high.u = half(high.h) + rootRound / c;
const rounded = (centre: { u: number; h: number }, r: number) => (rolled: number) => {
  const [du, dh] = [centre.u - rolled, centre.h];
  const length = Math.hypot(du, dh);
  return cut(rolled, centre.u + (r * du) / length, centre.h + (r * dh) / length);
};
const straight = (h: number) => {
  const rolled = (half(0) * c - h / s) / c;
  const off = half(0) * c - rolled * c;
  return cut(rolled, rolled + off * c, off * s);
};
// One side of the groove, from the outside of the pulley down to the bottom of the groove.
const curves: [(at: number) => Point, number, number][] = [
  [rounded(high, -rootRound), high.u, high.u - high.h / t],
  [straight, high.h - rootRound * s, low.h + tipRound * s],
  [rounded(low, tipRound), low.u - low.h / t, low.u],
];

// The centre and radius of the circle through three points.
const through = ([ax, ay]: Point, [bx, by]: Point, [cx, cy]: Point): Point => {
  const d = 2 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
  const [a, b, e] = [ax * ax + ay * ay, bx * bx + by * by, cx * cx + cy * cy];
  return [(a * (by - cy) + b * (cy - ay) + e * (ay - by)) / d, (a * (cx - bx) + b * (ax - cx) + e * (bx - ax)) / d];
};
type Arc = { a: Point; m: Point; b: Point; centre: Point };
const side: Arc[] = [];
// Each curve is drawn as arcs through three of its points. Their number does not change with the
// size, so that each face of a groove is there at every size: two along each round and one along
// the flank, which keep within 0.005 of the curves the rack cuts at every tooth count.
curves.forEach(([f, from, to], curve) => {
  const count = curve === 1 ? 1 : 2;
  for (let i = 0; i < count; i++) {
    const place = (x: number) => from + ((to - from) * (i + x)) / count;
    const a = side.length ? side[side.length - 1]!.b : f(from);
    const [m, b] = [f(place(0.5)), f(place(1))];
    side.push({ a, m, b, centre: through(a, m, b) });
  }
});

const mirrored = ([x, y]: Point): Point => [x, -y];
const turned = ([x, y]: Point, groove: number): Point => {
  const turn = (2 * Math.PI * (groove % teeth)) / teeth;
  return [x * Math.cos(turn) - y * Math.sin(turn), x * Math.sin(turn) + y * Math.cos(turn)];
};
const at = ([u, v]: Point) => ({ u, v });
// An arc turns counterclockwise from its start to its end.
const arc = (centre: Point, m: Point, a: Point, b: Point) => {
  const counter = (a[0] - centre[0]) * (m[1] - centre[1]) - (a[1] - centre[1]) * (m[0] - centre[0]) > 0;
  return { type: "arc", center: at(centre), start: at(counter ? a : b), end: at(counter ? b : a) };
};
const axis = { u: 0, v: 0 };
const top = side[0]!.a;
const bottom = side[side.length - 1]!.b;
// A face is named by the number of the curve it comes from, so each number says the same thing
// at every size: 1 is the bore, and groove g has 100 * (g + 1) and on: its two sides, its floor
// and the land after it.
const outline: { id: number; kind: object }[] = [];
for (let groove = 0; groove < teeth; groove++) {
  const place = (p: Point) => turned(p, groove);
  const on = (piece: number, kind: object) => outline.push({ id: 100 * (groove + 1) + piece, kind });
  side.forEach(({ a, m, b, centre }, i) => {
    on(1 + i, arc(place(centre), place(m), place(a), place(b)));
    on(11 + i, arc(place(mirrored(centre)), place(mirrored(m)), place(mirrored(a)), place(mirrored(b))));
  });
  on(20, { type: "arc", center: axis, start: at(place(mirrored(bottom))), end: at(place(bottom)) });
  on(21, { type: "arc", center: axis, start: at(place(top)), end: at(turned(mirrored(top), groove + 1)) });
}
if (bore > 0) outline.push({ id: 1, kind: { type: "circle", center: axis, radius: bore / 2 } });

part.start_over({ name: "XL belt pulley", size: `${teeth} XL, ${width} wide, ${bore > 0 ? `bore ${bore}` : "no bore"}` });
part.draw({ plane: "top", entities: outline });
part.rename({ feature: part.extrude({ sketch: "previous", depth: width, flip: false }).feature!, name: "Pulley" });
