//! Tolerance stacks of the P1 bracket's own dimensions, through the application's tools.
//!
//! The bracket's slot is 18 ±0.1 above datum A and its boss stands 15 ±0.1 above it. The
//! slot's centre clears the boss's top by their difference, worked by hand:
//!
//!   nominal  18 - 15         = 3
//!   least    17.9 - 15.1     = 2.8
//!   most     18.1 - 14.9     = 3.2
//!
//! A wall height of 30 +0.2/-0.1 is added to the part for a stack with unequal limits.
//! The wall's top is above the slot's centre by:
//!
//!   nominal  30 - 18         = 12
//!   least    29.9 - 18.1     = 11.8
//!   most     30.2 - 17.9     = 12.3
//!
//! A dimension with no limits, with a fit class, on several features or with no value on
//! the part gives the reason, by name, and no number.

#[path = "support/bracket_pmi.rs"]
mod bracket;

use bracket::{annotate, build, call, state};
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::state::AppState;
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_kernel_api::SurfaceKind;

/// A refused call's reason.
fn refused(state: &mut AppState, tool: &str, arguments: Value) -> String {
    let out = call_checked(&mut AppTools { state }, tool, arguments, &Caller::Mcp { client: "pmi-stack".into() });
    assert!(out.is_error, "{tool} was not refused: {}", out.content);
    out.content
}

fn links(picks: &[(&str, &str)]) -> Value {
    let links: Vec<Value> =
        picks.iter().map(|(name, direction)| json!({"name": name, "direction": direction})).collect();
    json!({ "links": links })
}

/// The three numbers of a line or a total, to a micrometre.
fn range(value: &Value) -> [f64; 3] {
    ["nominal_mm", "min_mm", "max_mm"].map(|key| (value[key].as_f64().unwrap() * 1e3).round() / 1e3)
}

#[test]
fn the_bracket_s_dimensions_stack_as_the_hand_calculation_says() {
    let mut s = state("P1 bracket");
    build(&mut s);
    annotate(&mut s);

    // The slot's centre above the boss's top.
    let stack = call(&mut s, "pmi_stack", links(&[("Slot height", "forward"), ("Boss height", "reverse")]));
    let lines = stack["contributions"].as_array().unwrap();
    assert_eq!(lines.len(), 2, "{stack}");
    assert_eq!(
        (&lines[0]["name"], &lines[0]["direction"], range(&lines[0])),
        (&json!("Slot height"), &json!("forward"), [18.0, 17.9, 18.1])
    );
    // Subtracted, the boss's limits swap ends: its most takes away the most.
    assert_eq!(
        (&lines[1]["name"], &lines[1]["direction"], range(&lines[1])),
        (&json!("Boss height"), &json!("reverse"), [-15.0, -15.1, -14.9])
    );
    assert_eq!(range(&stack["total"]), [3.0, 2.8, 3.2], "{stack}");
    // The other way round it is the same gap with the other sign.
    let back = call(&mut s, "pmi_stack", links(&[("Boss height", "forward"), ("Slot height", "reverse")]));
    assert_eq!(range(&back["total"]), [-3.0, -3.2, -2.8], "{back}");

    // Unequal limits: the wall's top above the slot's centre.
    let f = bracket::faces(&s, 30.0);
    let top = bracket::face(&s, SurfaceKind::Plane, [None, None, Some(30.0)]);
    call(
        &mut s,
        "pmi_add",
        json!({"kind": "distance", "name": "Wall height", "from_faces": [f.a], "to_faces": [top], "tolerance": "+0.2/-0.1"}),
    );
    let stack = call(&mut s, "pmi_stack", links(&[("Wall height", "forward"), ("Slot height", "reverse")]));
    assert_eq!(range(&stack["contributions"][0]), [30.0, 29.9, 30.2], "{stack}");
    assert_eq!(range(&stack["contributions"][1]), [-18.0, -18.1, -17.9], "{stack}");
    assert_eq!(range(&stack["total"]), [12.0, 11.8, 12.3], "{stack}");

    // The boss's height loses its limits: the stack has a reason and no number.
    call(
        &mut s,
        "pmi_add",
        json!({"kind": "distance", "name": "Boss height", "from_faces": [f.a], "to_faces": [f.boss_top],
               "replaces": "Boss height"}),
    );
    let reason = refused(&mut s, "pmi_stack", links(&[("Slot height", "forward"), ("Boss height", "reverse")]));
    assert_eq!(
        reason,
        "Boss height has no limits given as numbers, so the stack has no total. Give it limits: none is assumed."
    );
    assert!(!reason.chars().any(|c| c.is_ascii_digit()), "a reason, not an estimate: {reason}");
    call(&mut s, "undo", json!({}));
    assert_eq!(
        range(&call(&mut s, "pmi_stack", links(&[("Slot height", "forward"), ("Boss height", "reverse")]))["total"]),
        [3.0, 2.8, 3.2]
    );

    // A fit class is not a pair of numbers, and four holes are not one dimension.
    let reason = refused(&mut s, "pmi_stack", links(&[("Boss height", "forward"), ("Bore diameter", "reverse")]));
    assert!(reason.starts_with("Bore diameter has no limits given as numbers"), "{reason}");
    let reason = refused(&mut s, "pmi_stack", links(&[("Hole diameter", "forward")]));
    assert_eq!(reason, "Hole diameter is not one linear dimension. A stack takes a size on one feature or a distance.");
    // Nothing picked, and a name the part does not have.
    assert_eq!(refused(&mut s, "pmi_stack", json!({"links": []})), "Pick the dimensions to stack.");
    assert_eq!(
        refused(&mut s, "pmi_stack", links(&[("Shelf height", "forward")])),
        "The part has no item named `Shelf height`."
    );

    // The boss is made 2 mm taller, so its top is 17 above datum A. The stack follows
    // the part's own measure: 18 - 17 = 1, least 17.9 - 17.1 = 0.8, most 18.1 - 16.9 = 1.2.
    call(&mut s, "edit_extrude", json!({"feature": "Boss-Extrude3", "depth": 12, "flip": false}));
    let stack = call(&mut s, "pmi_stack", links(&[("Slot height", "forward"), ("Boss height", "reverse")]));
    assert_eq!(range(&stack["contributions"][1]), [-17.0, -17.1, -16.9], "{stack}");
    assert_eq!(range(&stack["total"]), [1.0, 0.8, 1.2], "{stack}");
}
