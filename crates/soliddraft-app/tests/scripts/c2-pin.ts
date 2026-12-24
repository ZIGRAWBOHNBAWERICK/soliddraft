// C2: a pin 0.2 mm too large, as a second body.
part.sketch({ plane: "top", shapes: [{ shape: "circle", center: [0, 0, 0], diameter: 30.2 }] });
part.extrude({ sketch: "previous", depth: 40, flip: false, merge: false });
