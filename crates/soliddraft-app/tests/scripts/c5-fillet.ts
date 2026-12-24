// C5: no fillet this size fits.
part.fillet({
  edges: part.edges({ feature: "Plate", side: "top", along: "x" }),
  radius: 90,
});
