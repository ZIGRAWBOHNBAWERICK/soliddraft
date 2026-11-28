//! A plate carrying the newer kinds of manufacturing information, built and annotated
//! through the application's tools: a counterbored, a blind and a blind tapped hole, a
//! chamfer read from each side, an edge break, a width, a basic distance and a basic angle,
//! a datum target, a composite and a projected position frame, a knurl and a face note.
//! A second, small plate carries a countersunk hole on its own.
#![allow(dead_code)]

use serde_json::{Value, json};
use soliddraft_app::state::AppState;
use soliddraft_kernel_api::SurfaceKind::{self, Cone, Cylinder, Plane};

/// How many items [`annotate`] puts on the plate.
pub const ITEMS: usize = 17;

use super::bracket::{call, face};

/// The 80 by 40 by 10 mm plate: three holes along its middle, two bores for the pattern
/// and one top edge cut back 2 mm along the top and 4 mm down the side.
pub fn build(state: &mut AppState) {
    call(
        state,
        "sketch",
        json!({"plane": "top", "shapes": [{"shape": "rectangle", "center": [40, 20, 0], "width": 80, "height": 40}]}),
    );
    call(state, "extrude", json!({"sketch": "Sketch1", "depth": 10, "flip": false}));
    // The chamfer comes before the holes: the kernel cuts an edge of a plain plate back
    // unevenly, and refuses once the top carries holes.
    let edge = state
        .doc
        .edges
        .iter()
        .find(|edge| (edge.midpoint.x - 80.0).abs() < 1e-6 && (edge.midpoint.z - 10.0).abs() < 1e-6)
        .expect("the top edge at x = 80");
    let edge = format!("{} \u{b7} {}", state.doc.feature(edge.feature).unwrap().name, edge.label);
    call(state, "chamfer", json!({"edges": [edge], "distance": 1}));
    call(state, "edit_chamfer", json!({"feature": "Chamfer1", "distance": 2, "other_distance": 4}));
    let cap = "Boss-Extrude1 \u{b7} End cap";
    for (x, extra) in [
        (12, json!({"counterbore": {"diameter": 10, "depth": 3}})),
        (50, json!({"depth": 7})),
        (68, json!({"depth": 7})),
    ] {
        let mut input = json!({"face": cap, "points": [[x, 20, 10]], "diameter": 4});
        input.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        call(state, "hole", input);
    }
    for x in [24, 46] {
        call(state, "hole", json!({"face": cap, "points": [[x, 32, 10]], "diameter": 6}));
    }
}

/// The name of the one face of `surface` that `wanted` picks by its centroid.
pub fn face_where(state: &AppState, surface: SurfaceKind, wanted: impl Fn([f64; 3]) -> bool) -> String {
    let found: Vec<_> = state
        .doc
        .faces
        .iter()
        .filter(|f| f.surface == surface && wanted([f.centroid.x, f.centroid.y, f.centroid.z].map(f64::from)))
        .collect();
    assert_eq!(found.len(), 1, "one {surface:?} face, found {}", found.len());
    format!("{} \u{b7} {}", state.doc.feature(found[0].feature).unwrap().name, found[0].label)
}

/// The faces the plate's items go on, by name.
pub struct Faces {
    pub top: String,
    pub bottom: String,
    pub left: String,
    pub near: String,
    pub far: String,
    pub side: String,
    pub bevel: String,
    pub bores: [String; 2],
}

pub fn faces(state: &AppState) -> Faces {
    let plane = |at| face(state, Plane, at);
    Faces {
        top: face_where(state, Plane, |[_, _, z]| (z - 10.0).abs() < 1e-3),
        bottom: plane([None, None, Some(0.0)]),
        left: plane([Some(0.0), None, None]),
        near: plane([None, Some(0.0), None]),
        far: plane([None, Some(40.0), None]),
        side: plane([Some(80.0), None, None]),
        // The only flat face that leans: between the top and the side.
        bevel: face_where(state, Plane, |[x, _, z]| x > 76.0 && x < 80.0 - 1e-3 && z > 6.0 && z < 10.0 - 1e-3),
        bores: [24.0, 46.0].map(|x| face(state, Cylinder, [Some(x), Some(32.0), None])),
    }
}

/// The items, in the order the part lists them, as `pmi_add` takes them.
pub fn items(state: &AppState) -> Vec<Value> {
    let f = faces(state);
    let wall = |x: f64, z: f64| face(state, Cylinder, [Some(x), Some(20.0), Some(z)]);
    let abc = json!([{"letter": "A"}, {"letter": "B"}, {"letter": "C"}]);
    vec![
        json!({"kind": "datum", "letter": "A", "faces": [f.top]}),
        json!({"kind": "datum", "letter": "B", "faces": [f.left]}),
        json!({"kind": "datum", "letter": "C", "faces": [f.near]}),
        // A target follows its datum: a part that reads the file lists them in that order.
        json!({"kind": "datum_target", "name": "Top target", "target": {"datum": "A", "number": 1, "face": f.top,
               "point_mm": [60, 8, 10], "kind": {"shape": "point"}}}),
        json!({"kind": "hole", "name": "Counterbored", "pilot_faces": [wall(12.0, 3.5)], "head_kind": "counterbore",
               "head_faces": [wall(12.0, 8.5)], "through": true, "tolerance": "+0.1/0"}),
        json!({"kind": "hole", "name": "Blind", "pilot_faces": [wall(50.0, 6.5)]}),
        json!({"kind": "hole", "name": "Blind and tapped", "pilot_faces": [wall(68.0, 6.5)], "drill_depth": "7",
               "thread": "M5x0.8-6H", "thread_depth": "4.5"}),
        json!({"kind": "width", "name": "Plate thickness", "flats": [[f.top], [f.bottom]], "tolerance": "\u{b1}0.1"}),
        json!({"kind": "chamfer", "name": "Bevel from the top", "bevel": [f.bevel], "sides": [[f.top], [f.side]]}),
        json!({"kind": "chamfer", "name": "Bevel from the side", "bevel": [f.bevel], "sides": [[f.side], [f.top]]}),
        json!({"kind": "edge_break", "name": "Break limit", "bevel": [f.bevel], "sides": [[f.top], [f.side]],
               "min_mm": "0.5", "max_mm": "4.5"}),
        json!({"kind": "basic_angle", "name": "Bevel angle", "planes": [[f.top], [f.bevel]]}),
        json!({"kind": "distance", "name": "Basic span", "from_faces": [f.near], "to_faces": [f.far],
               "tolerance": "basic"}),
        json!({"kind": "position_control", "name": "Bore pattern", "features": [[f.bores[0]], [f.bores[1]]],
               "frame": {"frame": "composite",
                   "upper": {"value_mm": "0.10", "diameter_zone": true, "material": "maximum", "datums": abc},
                   "lower": {"value_mm": "0.04", "diameter_zone": true, "material": "least",
                             "datums": [{"letter": "A"}, {"letter": "B"}]}}}),
        json!({"kind": "position_control", "name": "Projection", "faces": [f.bores[1]],
               "frame": {"frame": "single",
                   "segment": {"value_mm": "0.15", "diameter_zone": true, "datums": [{"letter": "A"}]},
                   "projected_zone": {"height_mm": "8", "direction": [0, 0, 1], "entry_faces": [f.top]}}}),
        json!({"kind": "knurl", "name": "Grip", "faces": [f.bores[0]], "designation": "RGE 0.8 DIN 82"}),
        json!({"kind": "face_note", "name": "Mask", "faces": [f.far], "text": "Mask this face\nDo not coat"}),
    ]
}

/// Adds the items and the part's notes. A composite frame is ASME's, so the part says so.
pub fn annotate(state: &mut AppState) {
    for item in items(state) {
        let added = call(state, "pmi_add", item.clone());
        assert!(added["added"].get("problem").is_none(), "{item}: {added}");
    }
    call(
        state,
        "pmi_notes",
        json!({"standard": "ASME Y14.5-2018", "general_tolerance": "ISO 2768-m", "material": "6061-T6"}),
    );
}

/// A 40 by 20 by 10 mm plate with one hole through it, countersunk to 8 mm at 90 degrees.
pub fn build_countersunk(state: &mut AppState) {
    call(
        state,
        "sketch",
        json!({"plane": "top", "shapes": [{"shape": "rectangle", "center": [20, 10, 0], "width": 40, "height": 20}]}),
    );
    call(state, "extrude", json!({"sketch": "Sketch1", "depth": 10, "flip": false}));
    call(
        state,
        "hole",
        json!({"face": "Boss-Extrude1 \u{b7} End cap", "points": [[20, 10, 10]], "diameter": 4,
               "countersink": {"diameter": 8, "angle": 90}}),
    );
}

/// The countersunk hole as one item: its pilot wall and its cone.
pub fn annotate_countersunk(state: &mut AppState) {
    let pilot = face(state, Cylinder, [Some(20.0), Some(10.0), None]);
    let cone = face(state, Cone, [Some(20.0), Some(10.0), None]);
    let item = json!({"kind": "hole", "name": "Countersunk", "pilot_faces": [pilot], "head_kind": "countersink",
                      "head_faces": [cone], "through": true});
    let added = call(state, "pmi_add", item.clone());
    assert!(added["added"].get("problem").is_none(), "{item}: {added}");
}
