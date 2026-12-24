version(1);
// C3: a turned shaft with a snap ring groove.

part.start_over();

// The shoulder, 30 across and 50 long.
part.sketch({ plane: "top", shapes: [{ shape: "circle", center: [0, 0, 0], diameter: 30 }] });
part.rename({ feature: part.extrude({ sketch: "previous", depth: 50, flip: false }).feature!, name: "Shoulder" });

// The journal: the bearing sits here.
part.sketch({
  plane: "top",
  offset: 50,
  shapes: [{ shape: "circle", center: [0, 0, 50], diameter: 20 /* bearing seat */ }],
});
part.rename({ feature: part.extrude({ sketch: "previous", depth: 40, flip: false }).feature!, name: "Journal" });

// The groove, 30 from the shoulder.
part.sketch({
  plane: "top",
  offset: 80,
  shapes: [
    { shape: "circle", center: [0, 0, 80], diameter: 40 },
    { shape: "circle", center: [0, 0, 80], diameter: 18.5 },
  ],
});
part.rename({
  feature: part.cut({ sketch: "previous", through_all: false, depth: 1.3, flip: true }).feature!,
  name: "Groove",
});

part.set_material({ material: "Steel", density_kg_m3: 7850 });
