version(1);
// An XL timing belt, pitch 5.08, round two pulleys: ISO 19347. The first pulley is at the
// origin and the second along X at the distance the belt gives, which the part's name states.
const first = size("first", 20, { min: 10, max: 72, label: "Teeth of the first pulley" });
const second = size("second", 20, { min: 10, max: 72, label: "Teeth of the second pulley" });
const teeth = size("teeth", 60, {
  choices: [30, 35, 40, 45, 50, 55, 60, 65, 70, 75, 80, 85, 90, 95, 100, 105, 110, 115, 120, 125, 130],
  label: "Teeth of the belt",
});
const width = size("width", 9.5, { choices: [6.4, 7.9, 9.5], label: "Width" });
if (!Number.isInteger(first) || !Number.isInteger(second)) throw new Error("A pulley has a whole number of teeth.");

// The belt's teeth, XL: the angle between their flanks is 50 degrees, they are 1.27 high and
// 2.57 wide at the root, their corners have radius 0.38 and the belt is 2.3 thick. The numbers
// agree in York's table and in SinoConve's (ISO 5296 states the angle and the width). The
// standard pitch lengths are York's, 60XL to 260XL.
const pitch = 5.08;
const flank = (25 * Math.PI) / 180;
const height = 1.27;
const root = 2.57;
const round = 0.38;
const thickness = 2.3;
// From the outside of a pulley out to the belt's pitch line.
const line = 0.254;
// The belt is drawn with 0.05 of play in its teeth and 0.025 off each pulley, so that it does
// not touch where it should run free.
const play = 0.025;

// How far along the belt its first tooth stands from the far side of the first pulley.
const lead = 0;

const radii = [(first * pitch) / (2 * Math.PI), (second * pitch) / (2 * Math.PI)];
const length = teeth * pitch;
// The angle by which the spans lean, and the belt's length, with the pulleys this far apart.
const lean = (apart: number) => Math.asin((radii[1]! - radii[0]!) / apart);
const around = (apart: number) => {
  const g = lean(apart);
  return 2 * apart * Math.cos(g) + radii[0]! * (Math.PI - 2 * g) + radii[1]! * (Math.PI + 2 * g);
};
const nearest = radii[0]! + radii[1]! - 2 * line + 1;
if (around(nearest) > length) {
  const needed = Math.ceil(around(nearest) / pitch / 5) * 5;
  throw new Error(`A belt of ${teeth} teeth is too short for these pulleys. It needs at least ${needed}.`);
}
let [near, far] = [nearest, length];
for (let i = 0; i < 100; i++) {
  const middle = (near + far) / 2;
  if (around(middle) > length) far = middle;
  else near = middle;
}
const apart = (near + far) / 2;
const g = lean(apart);

// The pitch line, counterclockwise from the far side of the first pulley: arcs on the pulleys
// and the two spans between them.
type Point = [number, number];
type Piece = { from: number; long: number } & ({ centre: Point; radius: number; angle: number } | { start: Point; way: Point });
const on = (centre: Point, radius: number, angle: number): Point => [
  centre[0] + radius * Math.cos(angle),
  centre[1] + radius * Math.sin(angle),
];
const centres: Point[] = [[0, 0], [apart, 0]];
const upper = Math.PI / 2 + g;
const span = apart * Math.cos(g);
const pieces: Piece[] = [];
const then = (long: number, shape: { centre: Point; radius: number; angle: number } | { start: Point; way: Point }) => {
  const from = pieces.reduce((sum, piece) => sum + piece.long, 0);
  pieces.push({ from, long, ...shape });
};
then(radii[0]! * (Math.PI / 2 - g), { centre: centres[0]!, radius: radii[0]!, angle: Math.PI });
then(span, { start: on(centres[0]!, radii[0]!, -upper), way: [Math.cos(g), Math.sin(-g)] });
then(radii[1]! * (Math.PI + 2 * g), { centre: centres[1]!, radius: radii[1]!, angle: -upper });
then(span, { start: on(centres[1]!, radii[1]!, upper), way: [-Math.cos(g), -Math.sin(g)] });
then(radii[0]! * (Math.PI / 2 - g), { centre: centres[0]!, radius: radii[0]!, angle: upper });

const plus = ([x, y]: Point, [a, b]: Point, k = 1): Point => [x + k * a, y + k * b];
const at = ([u, v]: Point) => ({ u, v });
// Which piece holds the pitch line at length s, and there the point `inwards` of it, the way
// along the belt and the way inwards.
const holding = (s: number) => {
  const wrapped = ((s % length) + length) % length;
  const i = pieces.findIndex((piece) => wrapped < piece.from + piece.long);
  return { i: i < 0 ? pieces.length - 1 : i, s: wrapped };
};
const frame = (piece: Piece, s: number, inwards: number) => {
  if ("centre" in piece) {
    const angle = piece.angle + (s - piece.from) / piece.radius;
    const out: Point = [Math.cos(angle), Math.sin(angle)];
    return { point: plus(piece.centre, out, piece.radius - inwards), along: [-out[1], out[0]] as Point, in: [-out[0], -out[1]] as Point };
  }
  const inward: Point = [-piece.way[1], piece.way[0]];
  return { point: plus(plus(piece.start, piece.way, s - piece.from), inward, inwards), along: piece.way, in: inward };
};
// The land between the teeth lies this far inside the pitch line, and the belt's back outside it.
const land = line - play;
const back = thickness - height - land;

const cross = (c: Point, a: Point, b: Point) => (a[0] - c[0]) * (b[1] - c[1]) - (a[1] - c[1]) * (b[0] - c[0]);
// The shorter arc between two points; an arc turns counterclockwise from its start to its end.
const arc = (centre: Point, a: Point, b: Point) =>
  cross(centre, a, b) > 0
    ? { type: "arc", center: at(centre), start: at(a), end: at(b) }
    : { type: "arc", center: at(centre), start: at(b), end: at(a) };
const straight = (a: Point, b: Point) => ({ type: "line", a: at(a), b: at(b) });

const t = Math.tan(flank);
const c = Math.cos(flank);
const half = root / 2 - play;
// From a tooth's middle to where the round of its root meets a flat land.
const reach = half + round * Math.tan(Math.PI / 4 - flank / 2);
type Meet = { piece: number; point: Point };
// A face is named by the number of the curve it comes from, so each number says the same thing
// at every size: 1 to 4 are the back, and tooth t has 100 * (t + 1) and on: its two sides, its
// tip and the land after it, by the part of the pitch line that land lies on.
const outline: { id: number; kind: object }[] = [];
const named = (tooth: number, piece: number, kind: object) => outline.push({ id: 100 * (tooth + 1) + piece, kind });
const meets: [Meet, Meet][] = [];
for (let tooth = 0; tooth < teeth; tooth++) {
  const middle = lead + tooth * pitch;
  const own = holding(middle);
  const f = frame(pieces[own.i]!, own.s, land);
  // A point of the tooth: across it, and down from the land.
  const spot = (across: number, down: number) => plus(plus(f.point, f.along, across), f.in, down);
  const pair = [-1, 1].map((way, half) => {
    const flankAt = (down: number) => spot(way * (half - down * t), down);
    // Down the flank, and straight out of the tooth from it.
    const rise: Point = [f.in[0] * c - way * f.along[0] * c * t, f.in[1] * c - way * f.along[1] * c * t];
    const out = plus([way * c * f.along[0], way * c * f.along[1]], f.in, c * t);
    // Where the round of the root meets the land of the piece there: the land is that of the
    // pitch line's own piece, which near a pulley's edge may not be the tooth's.
    const meeting = (i: number) => {
      const piece = pieces[i]!;
      const base = spot(way * (half + round / c), 0);
      // From the base along the depth, the centre keeps its distance from the flank.
      const deeper = plus(f.in, f.along, -way * t);
      if ("centre" in piece) {
        const [dx, dy] = [base[0] - piece.centre[0], base[1] - piece.centre[1]];
        const inner = piece.radius - land - round;
        const [a, b, e] = [deeper[0] ** 2 + deeper[1] ** 2, 2 * (dx * deeper[0] + dy * deeper[1]), dx * dx + dy * dy - inner * inner];
        const roots = [-1, 1].map((k) => (-b + k * Math.sqrt(b * b - 4 * a * e)) / (2 * a));
        const down = Math.abs(roots[0]! - round) < Math.abs(roots[1]! - round) ? roots[0]! : roots[1]!;
        const centre = plus(base, deeper, down);
        const [x, y] = [centre[0] - piece.centre[0], centre[1] - piece.centre[1]];
        const k = (piece.radius - land) / Math.hypot(x, y);
        const point: Point = [piece.centre[0] + k * x, piece.centre[1] + k * y];
        let turn = Math.atan2(y, x) - piece.angle;
        turn -= 2 * Math.PI * Math.round((turn - piece.long / piece.radius / 2) / (2 * Math.PI));
        return { point, centre, s: piece.from + turn * piece.radius };
      }
      const inward: Point = [-piece.way[1], piece.way[0]];
      const edge = plus(piece.start, inward, land);
      const down =
        (round - (inward[0] * (base[0] - edge[0]) + inward[1] * (base[1] - edge[1]))) /
        (inward[0] * deeper[0] + inward[1] * deeper[1]);
      const centre = plus(base, deeper, down);
      const point = plus(centre, inward, -round);
      return { point, centre, s: piece.from + (point[0] - piece.start[0]) * piece.way[0] + (point[1] - piece.start[1]) * piece.way[1] };
    };
    let piece = holding(middle + way * reach).i;
    let met = meeting(piece);
    const [start, end] = [pieces[piece]!.from, pieces[piece]!.from + pieces[piece]!.long];
    const wrapped = met.s - length * Math.round((met.s - (start + end) / 2) / length);
    if (wrapped < start || wrapped > end) {
      const next = (piece + (wrapped < start ? pieces.length - 1 : 1)) % pieces.length;
      const other = meeting(next);
      const [a, b] = [pieces[next]!.from, pieces[next]!.from + pieces[next]!.long];
      const there = other.s - length * Math.round((other.s - (a + b) / 2) / length);
      if (there >= a && there <= b) [piece, met] = [next, other];
      // The two pieces meet within the round: it ends where they do, on a circle of the same
      // radius that touches the flank.
      else {
        const edge = wrapped < start ? start : end;
        const point = frame(pieces[piece]!, edge, land).point;
        const [dx, dy] = [point[0] - flankAt(0)[0], point[1] - flankAt(0)[1]];
        const stands = dx * out[0] + dy * out[1];
        const along = dx * rise[0] + dy * rise[1] + Math.sqrt(Math.max(0, round * round - (round - stands) ** 2));
        met = { point, centre: plus(plus(flankAt(0), rise, along), out, round), s: edge };
      }
    }
    const leaves = plus(met.centre, out, -round);
    // The round of the tip.
    const down = height - round;
    const tipCentre = spot(way * (half - down * t - round / c), down);
    const flankEnd = plus(tipCentre, out, round);
    const tipStart = plus(tipCentre, f.in, round);
    [arc(met.centre, met.point, leaves), straight(leaves, flankEnd), arc(tipCentre, flankEnd, tipStart)].forEach((kind, i) =>
      named(tooth, 1 + 3 * half + i, kind),
    );
    return { piece, point: met.point, tip: tipStart };
  });
  named(tooth, 7, straight(pair[0]!.tip, pair[1]!.tip));
  meets.push([pair[0]!, pair[1]!]);
}
// The land from each tooth to the next, over the edges of the pulleys where it passes them.
meets.forEach(([, leaving], tooth) => {
  const [coming] = meets[(tooth + 1) % teeth]!;
  let [i, point] = [leaving.piece, leaving.point];
  for (;;) {
    const piece = pieces[i]!;
    const end = i === coming.piece ? coming.point : frame(piece, piece.from + piece.long, land).point;
    if (Math.hypot(end[0] - point[0], end[1] - point[1]) > 1e-9)
      named(tooth, 11 + i, "centre" in piece ? arc(piece.centre, point, end) : straight(point, end));
    if (i === coming.piece) break;
    [i, point] = [(i + 1) % pieces.length, end];
  }
});
// The back: an arc on each pulley and the two spans.
for (const [i, centre] of centres.entries()) {
  const r = radii[i]! + back;
  const angle = i === 0 ? upper : -upper;
  const sweep = i === 0 ? Math.PI - 2 * g : Math.PI + 2 * g;
  const [a, b] = [on(centre, r, angle), on(centre, r, angle + sweep)];
  outline.push({ id: 1 + i, kind: { type: "arc", center: at(centre), start: at(a), end: at(b) } });
}
outline.push(
  { id: 3, kind: straight(on(centres[0]!, radii[0]! + back, -upper), on(centres[1]!, radii[1]! + back, -upper)) },
  { id: 4, kind: straight(on(centres[1]!, radii[1]! + back, upper), on(centres[0]!, radii[0]! + back, upper)) },
);

const code = width === 6.4 ? "025" : width === 7.9 ? "031" : "037";
part.start_over({
  name: "XL timing belt",
  size: `${teeth * 2}XL${code} on ${first} and ${second} teeth, ${apart.toFixed(3)} apart`,
});
part.draw({ plane: "top", entities: outline });
part.rename({ feature: part.extrude({ sketch: "previous", depth: width, flip: false }).feature!, name: "Belt" });
