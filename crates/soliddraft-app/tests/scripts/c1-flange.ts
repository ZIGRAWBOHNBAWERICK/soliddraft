version(1); // C1: a bolted flange. The bolt holes come from a loop.
const bolts = size("bolts", 6, { min: 3, max: 12, label: "Bolt holes" });
const circle = 75;
const thickness = 12;

part.start_over();
part.sketch({ plane: "top", shapes: [{ shape: "circle", center: [0, 0, 0], diameter: 100 }] });
const disc = part.extrude({ sketch: "previous", depth: thickness, flip: false }).feature!;
part.rename({ feature: disc, name: "Disc" });
const top = part.face({ feature: "Disc", side: "top" });
part.hole({ face: top, points: [[0, 0, thickness]], diameter: 40 });

const points: number[][] = [];
for (let i = 0; i < bolts; i++) {
  const angle = (2 * Math.PI * i) / bolts;
  points.push([(circle / 2) * Math.cos(angle), (circle / 2) * Math.sin(angle), thickness]);
}
part.hole({ face: part.face({ feature: "Disc", side: "top" }), points, diameter: 9 });
part.set_material({ material: "Steel", density_kg_m3: 7850 });
print(`${bolts} bolt holes`);
