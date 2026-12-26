//! Engine only: a drafted round wall cut by a box turned about its axis.
use catallax_numbers::{Decider, current_operation_work, with_operation_budget};
use catallax_recipe::Recipe;
use serde_json::{Value, json};

fn circle(radius: f64) -> Value {
    let plane = json!({ "origin": [0.0, 0.0, 0.0], "normal": [0.0, 0.0, 1.0], "x_dir": [1.0, 0.0, 0.0] });
    let outer = soliddraft_kernel_api::Loop(vec![soliddraft_kernel_api::Segment::Circle {
        center: soliddraft_kernel_api::Point2::new(0.0, 0.0),
        radius,
    }]);
    let old = json!({ "format": "soliddraft-recipe/1", "name": "c", "result": "x", "steps": [
        { "id": "a", "op": "profile", "plane": plane, "loops": { "outer": outer, "holes": [] } },
        { "id": "x", "op": "extrude", "profile": "a", "distance": 2 } ] });
    let made = catallax_app::soliddraft::convert(&old.to_string()).unwrap();
    let all = serde_json::to_value(&made.recipe).unwrap();
    all["steps"].as_array().unwrap().iter().find(|s| s["op"] == "sketch").unwrap().clone()
}

#[test]
#[ignore = "engine reproduction: prints a table, some rows take minutes"]
fn window_leaning() {
    let still = json!({ "rotation": ["1", "0", "0", "0"], "translation": ["0", "0", "0"] });
    let named = |mut step: Value, id: &str| {
        step["id"] = json!(id);
        step
    };
    let targets: Vec<(&str, Vec<Value>)> = vec![
        ("cylinder", vec![json!({ "id": "target", "op": "cylinder", "radius": "40", "height": "25", "pose": still })]),
        (
            "frustum, slope 1/50",
            vec![
                json!({ "id": "target", "op": "cone", "base_radius": "40", "top_radius": "39.5", "height": "25", "pose": still }),
            ],
        ),
        (
            "drafted 1 degree",
            vec![
                named(circle(40.0), "outer"),
                json!({ "id": "target", "op": "extrude_tapered", "profile": "outer", "distance": "25", "angle": "1" }),
            ],
        ),
        (
            "drafted wall",
            vec![
                named(circle(40.0), "outer"),
                named(circle(38.0), "inner"),
                json!({ "id": "solid", "op": "extrude_tapered", "profile": "outer", "distance": "25", "angle": "1" }),
                json!({ "id": "room", "op": "extrude_tapered", "profile": "inner", "distance": "23", "angle": "1" }),
                json!({ "id": "target", "op": "boolean", "kind": "subtract", "target": "solid", "tool": "room" }),
            ],
        ),
    ];
    // The opening is drawn looking out from the axis, 37 from it, and goes 3.7 deep.
    let turns = [
        ("0", 0.0_f64, ["1", "1", "1", "1"]),
        ("36.87", (3.0_f64 / 4.0).atan(), ["2", "2", "4", "4"]),
        ("45", 45f64.to_radians(), ["0.585786437627", "0.585786437627", "1.414213562373", "1.414213562373"]),
    ];
    for (target, steps) in &targets {
        for (turn, angle, rotation) in turns {
            for (sides, top) in [
                ("straight", "1.6"),
                ("leaning 1 in 50", "1.575"),
                ("leaning 1 degree", "1.578181250"),
                ("leaning 1 degree, 12 digits", "1.578336934482"),
                ("leaning 1 in 5", "1.35"),
            ] {
                let name = format!("turned {turn}, sides {sides}");
                let (s, c) = angle.sin_cos();
                let at = |v: f64| format!("{}", (v * 1e6).round() / 1e6);
                let pose = json!({ "rotation": rotation, "translation": [at(37.0 * c), at(37.0 * s), "0"] });
                let minus = |v: &str| format!("-{v}");
                let line =
                    |i: usize, u: String, v: &str| json!({ "id": format!("s{i}"), "kind": "line", "to": [u, v] });
                let mut all = steps.clone();
                all.push(json!({ "id": "opening", "op": "sketch", "plane": pose, "loops": [[
                line(0, "1.6".into(), "7.9"), line(1, top.into(), "9.15"), line(2, minus(top), "9.15"), line(3, "-1.6".into(), "7.9")]] }));
                all.push(json!({ "id": "box", "op": "extrude", "profile": "opening", "distance": "3.7" }));
                all.push(
                    json!({ "id": "cut", "op": "boolean", "kind": "subtract", "target": "target", "tool": "box" }),
                );
                let recipe = json!({ "format": "catallax-recipe/3", "name": format!("{target}, box at {name}"), "result": "cut", "steps": all });
                let text = recipe.to_string();
                let parsed = match Recipe::parse(&text) {
                    Ok(p) => p,
                    Err(e) => {
                        println!("PROBE parse {target} {name}: {e:?}");
                        continue;
                    }
                };
                let start = std::time::Instant::now();
                let mut mass = String::new();
                let (what, used, measured) = with_operation_budget(1_000_000_000, || {
                    let built = catallax_features::evaluate(&parsed, &mut Decider::default());
                    let used = current_operation_work().used;
                    if let Ok(built) = &built {
                        let m = catallax_measure::mass_properties(
                            &built.model,
                            built.result,
                            &catallax_measure::Accuracy::default(),
                            &mut Decider::default(),
                        );
                        mass = match m {
                            Ok(m) => format!("volume {:?}", m.value.volume.lo.to_f64_nearest()),
                            Err(e) => format!("mass {}: {}", e.code, e.detail),
                        };
                    }
                    (
                        built.map(|_| "built").map_err(|e| format!("{e:?}").chars().take(300).collect::<String>()),
                        used,
                        current_operation_work().used - used,
                    )
                })
                .0;
                println!(
                    "PROBE {target} | {name} | {:.2}M | {what:?} | {mass} | {:.2}M | {} ms",
                    used as f64 / 1e6,
                    measured as f64 / 1e6,
                    start.elapsed().as_millis()
                );
                println!("RECIPE {target}, {name}: {text}");
            }
        }
    }
}
