version(1);
// A spur gear: the basic rack of ISO 53 profile A (pressure angle 20 degrees, addendum 1.0,
// dedendum 1.25 and root radius 0.38 of the module) with the geometry of ISO 21771. Its flanks
// are involutes and its roots the curves the rack's corners roll. Each tooth is 0.05 thinner on
// the pitch circle than the rack allows, so that two gears have play at their own distance.
const module = size("module", 2, { choices: [1, 1.25, 1.5, 2, 2.5, 3, 4, 5], label: "Module" });
const teeth = size("teeth", 20, { min: 1, max: 100, label: "Teeth" });
const width = size("width", 20, { min: 1, max: 500, label: "Width" });
const bore = size("bore", 12, { min: 0, max: 500, label: "Bore, 0 for none" });
// The modules are ISO 54's first choice from 1 to 5: they agree in IS 2535 part 2 (India's copy
// of ISO 54) and KHK's gear guide (JIS B 1701-2). The rack's numbers agree in IS 2535 part 1
// (India's copy of ISO 53) and the sample pages of ISO 53:1974 (iTeh).
if (!Number.isInteger(teeth)) throw new Error("A gear has a whole number of teeth.");
if (teeth < 17)
  throw new Error(
    "A gear needs at least 17 teeth. With fewer, the tool that cuts the teeth would also cut away the foot of each tooth and weaken it.",
  );

const angle = (20 * Math.PI) / 180;
const [s, c, t] = [Math.sin(angle), Math.cos(angle), Math.tan(angle)];
const thinner = 0.05;
const radius = (module * teeth) / 2;
const tipRadius = radius + module;
const rootRadius = radius - 1.25 * module;
const most = 2 * (rootRadius - module);
if (bore > most) throw new Error(`The bore can be at most ${(Math.floor(most * 10) / 10).toFixed(1)} here, so that metal stays under the teeth.`);

// The rack at a gap's middle: u runs along it and h from its pitch line towards the axis. It
// touches the gear's pitch circle after rolling s, where each of its points is at right angles
// to the line from that touching point.
type Point = [number, number];
const half = (Math.PI * module) / 4 + thinner / 2;
const round = 0.38 * module;
// The centre of the round at the rack's tip.
const h0 = 1.25 * module - round;
const u0 = half - h0 * t - round / c;
const cut = (rolled: number, u: number, h: number): Point => {
  const turn = rolled / radius;
  const [x, y] = [radius - h, u - rolled];
  return [x * Math.cos(turn) - y * Math.sin(turn), x * Math.sin(turn) + y * Math.cos(turn)];
};
// The involute the rack's flank rolls, by how deep in the rack the point that cuts it lies.
const involute = (h: number) => {
  const rolled = half - h / (s * c);
  return cut(rolled, rolled + (half - rolled) * c * c, h);
};
// The root curve the rack's rounded corner rolls, by how far the rack has rolled.
const root = (rolled: number) => {
  const [du, dh] = [u0 - rolled, h0];
  const length = Math.hypot(du, dh);
  return cut(rolled, u0 + (round * du) / length, h0 + (round * dh) / length);
};

// The flank runs from the tip circle down to where the root curve takes over.
const tip = s * s * (radius - Math.sqrt(radius * radius + (tipRadius * tipRadius - radius * radius) / (s * s)));
let deep = h0 + round * s;
let rolled = u0 - h0 / t;
// With 17 teeth the corner reaches a hair past the base circle: the two curves then cross
// above it, and the crossing is where one takes over from the other.
if (deep > radius * s * s) {
  const off = (at: number) => {
    const [x, y] = root(at);
    const far = Math.hypot(x, y);
    const h = s * s * (radius - Math.sqrt(Math.max(0, radius * radius - (radius * radius - far * far) / (s * s))));
    const [a, b] = involute(h);
    return { h, far, apart: Math.atan2(y, x) - Math.atan2(b, a) };
  };
  const base = radius * c;
  // The root curve leaves the root circle outwards: find where it passes the base circle.
  let [low, high] = [rolled, u0];
  for (let i = 0; i < 80; i++) {
    const middle = (low + high) / 2;
    if (off(middle).far > base) low = middle;
    else high = middle;
  }
  [low, high] = [rolled, low];
  const sign = Math.sign(off(high).apart);
  for (let i = 0; i < 80; i++) {
    const middle = (low + high) / 2;
    if (Math.sign(off(middle).apart) === sign) high = middle;
    else low = middle;
  }
  rolled = high;
  deep = off(high).h;
}

// Cubic pieces that match a curve and its direction at their ends. Their number does not change
// with the size, so that each face of a tooth is there at every size: three along the flank and
// six along the root, closer together where it bends most. They keep within 0.001 of the true
// curves at every module and tooth count.
type Piece = [Point, Point, Point, Point];
const pieces: Piece[] = [];
const fit = (f: (at: number) => Point, from: number, to: number, count: number, spread: (x: number) => number, a: Point) => {
  const step = (to - from) * 1e-6;
  const slope = (at: number): Point => {
    const [p, q] = [f(at - step), f(at + step)];
    return [(q[0] - p[0]) / (2 * step), (q[1] - p[1]) / (2 * step)];
  };
  const place = (i: number) => from + (to - from) * spread(i / count);
  for (let i = 0; i < count; i++) {
    const [low, high] = [place(i), place(i + 1)];
    const b = f(high);
    const [m, n] = [slope(low), slope(high)];
    const k = (high - low) / 3;
    pieces.push([a, [a[0] + k * m[0], a[1] + k * m[1]], [b[0] - k * n[0], b[1] - k * n[1]], b]);
    a = b;
  }
};
// One side of a gap, from the tip circle down to the root circle.
fit(involute, tip, deep, 3, (x) => x, involute(tip));
fit(root, rolled, u0, 6, (x) => (x * (3 - x)) / 2, pieces[pieces.length - 1]![3]);

const top = pieces[0]![0];
const bottom = pieces[pieces.length - 1]![3];
const mirrored = ([x, y]: Point): Point => [x, -y];
// A gap lies between each two teeth, and a tooth points along X.
const turned = ([x, y]: Point, gap: number): Point => {
  const turn = (Math.PI * (2 * (gap % teeth) + 1)) / teeth;
  return [x * Math.cos(turn) - y * Math.sin(turn), x * Math.sin(turn) + y * Math.cos(turn)];
};
const at = ([u, v]: Point) => ({ u, v });
const axis = { u: 0, v: 0 };
// A face is named by the number of the curve it comes from, so each number says the same thing
// at every size: 1 is the bore, and tooth t has 100 * (t + 1) and on: its side towards the tooth
// before it, its tip, its side towards the next and the foot of the gap after it.
const outline: { id: number; kind: object }[] = [];
const on = (tooth: number, piece: number, kind: object) => outline.push({ id: 100 * ((tooth % teeth) + 1) + piece, kind });
const spline = (points: Point[]) => ({ type: "spline", mode: "control", points: points.map(at) });
for (let gap = 0; gap < teeth; gap++) {
  pieces.forEach((piece, i) => {
    on(gap + 1, 1 + i, spline(piece.map((p) => turned(p, gap))));
    on(gap, 11 + i, spline(piece.map((p) => turned(mirrored(p), gap))));
  });
  on(gap, 20, { type: "arc", center: axis, start: at(turned(mirrored(bottom), gap)), end: at(turned(bottom, gap)) });
  on(gap + 1, 10, { type: "arc", center: axis, start: at(turned(top, gap)), end: at(turned(mirrored(top), gap + 1)) });
}
if (bore > 0) outline.push({ id: 1, kind: { type: "circle", center: axis, radius: bore / 2 } });

part.start_over({ name: "Spur gear", size: `module ${module}, ${teeth} teeth, ${width} wide, ${bore > 0 ? `bore ${bore}` : "no bore"}` });
part.draw({ plane: "top", entities: outline });
part.rename({ feature: part.extrude({ sketch: "previous", depth: width, flip: false }).feature!, name: "Gear" });
