version(1);
// A single-row deep groove ball bearing of the 62 series. ISO 15 sets the bore, the outside
// diameter, the width and the corner radius. What is inside is this generator's own: balls,
// two rings with a groove each, a gap of 0.005 at each groove and no cage.
const bore = size("bore", 20, { choices: [10, 12, 15, 17, 20, 25, 30, 35, 40, 45, 50], label: "Bore" });

// The outside diameter, the width and the least corner radius, by bore. Every number agrees in
// NSK's page of each bearing, 6200 to 6210, and Miki Pulley's extract of JIS B 1512; for 6207
// and 6209, which the extract leaves out, in NSK's page and SKF's datasheet.
const bearings: Record<number, [number, number, number]> = {
  10: [30, 9, 0.6],
  12: [32, 10, 0.6],
  15: [35, 11, 0.6],
  17: [40, 12, 0.6],
  20: [47, 14, 1],
  25: [52, 15, 1],
  30: [62, 16, 1],
  35: [72, 17, 1.1],
  40: [80, 18, 1.1],
  45: [85, 19, 1.1],
  50: [90, 20, 1.1],
};
const [outside, width, corner] = bearings[bore]!;

// The balls: three tenths of the difference of the diameters, to the nearest 1/32 inch, on the
// middle circle, as many as fit with 1.6 diameters each.
const ball = Math.round((0.3 * (outside - bore)) / 0.79375) * 0.79375;
const circle = (bore + outside) / 4;
const count = Math.floor((2 * Math.PI * circle) / (1.6 * ball));
// Each groove is 0.52 ball diameters round, and the shoulders stand 0.3 ball diameters off the
// middle circle.
const groove = 0.52 * ball;
const offset = groove - ball / 2 - 0.005;
const gap = 0.3 * ball;
const reach = Math.sqrt(groove * groove - (gap + offset) * (gap + offset));
const middle = width / 2;

part.start_over({ name: "Ball bearing", size: `62${String(bore < 20 ? [10, 12, 15, 17].indexOf(bore) : bore / 5).padStart(2, "0")}, ${bore} x ${outside} x ${width}` });

// One ring's section, from the axis outwards: `wall` is its bore or outside, where the corners
// are rounded, and `side` says which way its shoulder lies from there.
const section = (wall: number, side: 1 | -1) => {
  const shoulder = circle - side * gap;
  const centre = { u: circle + side * offset, v: middle };
  const round = wall + side * corner;
  const low = { u: shoulder, v: middle - reach };
  const high = { u: shoulder, v: middle + reach };
  const line = (a: object, b: object) => ({ type: "line", a, b });
  // An arc turns counterclockwise from its start to its end.
  const arc = (center: object, a: object, b: object) => ({ type: "arc", center, start: side > 0 ? a : b, end: side > 0 ? b : a });
  return [
    line({ u: round, v: 0 }, { u: shoulder, v: 0 }),
    line({ u: shoulder, v: 0 }, low),
    arc(centre, high, low),
    line(high, { u: shoulder, v: width }),
    line({ u: shoulder, v: width }, { u: round, v: width }),
    arc({ u: round, v: width - corner }, { u: round, v: width }, { u: wall, v: width - corner }),
    line({ u: wall, v: width - corner }, { u: wall, v: corner }),
    arc({ u: round, v: corner }, { u: wall, v: corner }, { u: round, v: 0 }),
  ].map((kind, i) => ({ id: i + 1, kind }));
};
const turn = (name: string, origin: number[], entities: { id: number; kind: object }[], merge: boolean) => {
  part.draw({ plane: "front", entities });
  const turned = part.revolve({ sketch: "previous", axis_origin: origin, axis_direction: [0, 0, 1], angle_deg: 360, merge });
  part.rename({ feature: turned.feature!, name });
};
turn("Inner ring", [0, 0, 0], section(bore / 2, 1), true);
turn("Outer ring", [0, 0, 0], section(outside / 2, -1), false);

// Each ball is a half disc turned about its own diameter: only quarter turns can copy a body
// about an axis exactly.
for (let i = 0; i < count; i++) {
  const around = (2 * Math.PI * i) / count;
  const [x, y] = [circle * Math.cos(around), circle * Math.sin(around)];
  const left = { u: x - ball / 2, v: y };
  const right = { u: x + ball / 2, v: y };
  part.draw({
    plane: "top",
    offset: middle,
    entities: [
      { type: "arc", center: { u: x, v: y }, start: right, end: left },
      { type: "line", a: left, b: right },
    ].map((kind, n) => ({ id: n + 1, kind })),
  });
  const turned = part.revolve({
    sketch: "previous",
    axis_origin: [x, y, middle],
    axis_direction: [1, 0, 0],
    angle_deg: 360,
    merge: false,
  });
  part.rename({ feature: turned.feature!, name: `Ball ${i + 1}` });
}
