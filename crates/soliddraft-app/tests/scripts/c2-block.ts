version(1); // C2: a bearing block. The chamfer goes on every edge of the bore.
const height = size("height", 40, { min: 20, max: 80, label: "Height" });

part.start_over();
part.sketch({ plane: "top", shapes: [{ shape: "rectangle", center: [0, 0, 0], width: 100, height: 60 }] });
part.rename({ feature: part.extrude({ sketch: "previous", depth: height, flip: false }).feature!, name: "Block" });
part.fillet({ edges: part.edges({ feature: "Block", along: "z" }), radius: 6 });
const bore = part.hole({ face: part.face({ feature: "Block", side: "top" }), points: [[0, 0, height]], diameter: 30 });
part.rename({ feature: bore.feature!, name: "Bore" });

const rims = part.edges({ feature: "Bore" });
part.chamfer({ edges: rims, distance: 1 });
print(`${rims.length} bore edges`);
