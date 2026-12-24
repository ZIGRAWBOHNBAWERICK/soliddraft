// The plate the bad scripts run on.
part.start_over();
part.sketch({ plane: "top", shapes: [{ shape: "rectangle", center: [0, 0, 0], width: 120, height: 80 }] });
part.rename({ feature: part.extrude({ sketch: "previous", depth: 10, flip: false }).feature!, name: "Plate" });
const top = () => part.face({ feature: "Plate", side: "top" });
part.sketch({ plane: top(), shapes: [{ shape: "rectangle", center: [0, 0, 10], width: 60, height: 40 }] });
const pocket = part.cut({ sketch: "previous", through_all: false, depth: 6, flip: false }).feature!;
part.fillet({ edges: part.edges({ feature: pocket, along: "z" }), radius: 5 });
const points = [-50, 50].flatMap((x) => [-30, 30].map((y) => [x, y, 10]));
part.hole({ face: top(), points, diameter: 6.6 });
