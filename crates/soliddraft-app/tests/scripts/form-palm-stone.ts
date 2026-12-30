// A palm stone: the smooth shape of a box cage, cut flat at half height, its base edge rounded.
part.form({ cage: {"form":1,"points":[["-65.515","-39.309","33.353"],["65.515","-39.309","33.353"],["65.515","39.309","33.353"],["-65.515","39.309","33.353"],["-65.515","-39.309","-33.353"],["-65.515","39.309","-33.353"],["65.515","39.309","-33.353"],["65.515","-39.309","-33.353"]],"point_ids":[1,2,3,4,5,6,7,8],"faces":[[0,1,2,3],[4,5,6,7],[4,7,1,0],[5,3,2,6],[7,6,2,1],[4,0,3,5]],"face_ids":[1,2,3,4,5,6],"next_id":9} });
part.sketch({ plane: "top", offset: 0, shapes: [{ shape: "rectangle", center: [0, 0, 0], width: 420, height: 420 }] });
part.cut({ sketch: "previous", through_all: true, depth: 1, flip: false });
part.fillet({ edges: part.edges({ face: part.face({ side: "bottom" }) }), radius: 3 });
