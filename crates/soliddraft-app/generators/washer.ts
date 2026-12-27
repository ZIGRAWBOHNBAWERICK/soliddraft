version(1);
// A plain washer, product grade A: ISO 7089.
const diameter = size("diameter", 8, { choices: [3, 4, 5, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24], label: "Thread size" });

// The hole, the outside diameter and the thickness, by thread size. Every number agrees in two
// tables of ISO 7089: Normtorial's and Mechcodex's; for M22, which Mechcodex leaves out,
// Normtorial's and Engineering Hardware's.
const washers: Record<number, [number, number, number]> = {
  3: [3.2, 7, 0.5],
  4: [4.3, 9, 0.8],
  5: [5.3, 10, 1],
  6: [6.4, 12, 1.6],
  8: [8.4, 16, 1.6],
  10: [10.5, 20, 2],
  12: [13, 24, 2.5],
  14: [15, 28, 2.5],
  16: [17, 30, 3],
  18: [19, 34, 3],
  20: [21, 37, 3],
  22: [23, 39, 3],
  24: [25, 44, 4],
};
const [hole, outside, thickness] = washers[diameter]!;

part.start_over({ name: "Plain washer", size: `M${diameter}` });
part.sketch({
  plane: "top",
  shapes: [
    { shape: "circle", center: [0, 0], diameter: outside },
    { shape: "circle", center: [0, 0], diameter: hole },
  ],
});
part.rename({ feature: part.extrude({ sketch: "previous", depth: thickness, flip: false }).feature!, name: "Washer" });
