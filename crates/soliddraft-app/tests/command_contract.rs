//! Stable command ids, shortcuts, agent schemas and availability against the frozen contract.

#[path = "support/ui.rs"]
mod ribbon;

#[path = "support/configuration_registry.rs"]
mod configuration_registry;

use ribbon::App;
use serde_json::{Map, Value, json};
use soliddraft_app::commands::{self, Agents, Context, History, Tab};
use soliddraft_app::state::{AppAction, AppState, RibbonTab};
use std::collections::HashSet;

/// A schema without its prose: names, types and requiredness are the contract.
fn plain(schema: &Value) -> Value {
    match schema {
        Value::Object(fields) => Value::Object(
            fields.iter().filter(|(k, _)| *k != "description").map(|(k, v)| (k.clone(), plain(v))).collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(plain).collect()),
        other => other.clone(),
    }
}

fn agents(kind: Agents) -> &'static str {
    match kind {
        Agents::None => "none",
        Agents::App(_) => "app",
        Agents::Tool => "tool",
        Agents::Verb => "verb",
        Agents::Mcp => "mcp",
    }
}

/// What a move on the ribbon must leave alone, command by command.
fn contract(fixtures: &[(&str, &AppState)]) -> Value {
    let mut rows = Map::new();
    for c in commands::all() {
        let keys: Vec<Value> = c
            .keys
            .iter()
            .map(|k| json!({ "scope": format!("{:?}", k.scope), "chord": k.text(), "while_typing": k.fires_while_typing() }))
            .collect();
        let tool = c.agents.has_tool().then(|| {
            let spec = c.tool_spec();
            json!({ "name": spec.name, "input": plain(&spec.input_schema) })
        });
        let mut availability = Map::new();
        for (name, state) in fixtures {
            let here = json!({ "enabled": c.is_enabled(state), "offered": c.available(Context::of(state)) });
            availability.insert((*name).to_owned(), here);
        }
        rows.insert(
            c.id.to_owned(),
            json!({
                "workspace": format!("{:?}", c.workspace),
                "keys": keys,
                "undo": c.undo.label(),
                "agents": agents(c.agents),
                "tool": tool,
                "availability": availability,
            }),
        );
    }
    let sorted = |ids: Vec<String>| {
        let mut ids = ids;
        ids.sort();
        ids
    };
    json!({
        "commands": rows,
        "agent_tools": sorted(commands::for_agents().map(|c| c.tool_spec().name.to_string()).collect()),
        "verbs": sorted(commands::verbs().map(|c| c.id.to_owned()).collect()),
    })
}

/// The four fixtures, settled, in one contract.
fn observed() -> Value {
    fn settled(mut app: App) -> App {
        app.run_steps(30);
        ribbon::until(&mut app, "the proof", |a| !a.state().state.doc.proof_pending());
        app.render().expect("the fixture renders");
        app
    }
    let blank = settled(ribbon::app(ribbon::blank()));
    let sketch = settled(ribbon::app(ribbon::sketch()));
    let plate = settled(ribbon::app(ribbon::plate()));
    let mut assembly = settled(ribbon::app(ribbon::blank()));
    ribbon::menu(&mut assembly, "File", "New assembly");
    assembly.run_steps(30);
    assert!(assembly.state().state.assembly.is_active(), "the assembly is the active document");
    assembly.render().expect("the assembly renders");
    contract(&[
        ("blank", &blank.state().state),
        ("sketch", &sketch.state().state),
        ("plate", &plate.state().state),
        ("assembly", &assembly.state().state),
    ])
}

/// The contract main had before the merge, frozen from a run on its sources.
/// Shell gained one optional input, in its tool and in its proposal line. Takes it out after
/// checking it, so the rest of the frozen contract still has to match.
fn before_all_faces(id: &str, current: &mut Value) {
    let properties = match id {
        "shell" => current.pointer_mut("/tool/input/properties"),
        "propose" => current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .and_then(|lines| lines.iter_mut().find(|line| line["properties"]["op"]["const"] == "shell"))
            .map(|line| &mut line["properties"]),
        _ => return,
    };
    let properties = properties.and_then(Value::as_object_mut).expect("the shell inputs");
    let added = properties.remove("all_faces").expect("shell takes all_faces");
    assert_eq!(added["type"], "boolean", "all_faces is one optional flag");
}

fn before_trim_modes(id: &str, current: &mut Value) {
    let variants = match id {
        "sketch_geometry" => current.pointer_mut("/tool/input/properties/operations/items/anyOf"),
        "propose" => current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .and_then(|lines| lines.iter_mut().find(|line| line["properties"]["op"]["const"] == "sketch_geometry"))
            .and_then(|line| line.pointer_mut("/properties/operations/items/anyOf")),
        _ => return,
    }
    .and_then(Value::as_array_mut)
    .expect("sketch operation variants");
    for tool in ["trim", "trim_corner", "trim_bounded"] {
        let variant = variants.iter_mut().find(|v| v["properties"]["tool"]["const"] == tool).unwrap();
        assert!(!variant["required"].as_array().unwrap().contains(&json!("options")), "trim options remain optional");
        let options =
            variant["properties"].as_object_mut().unwrap().remove("options").expect("trim construction options");
        assert_eq!(
            options,
            json!({
                "type":"object", "additionalProperties":false, "required":[],
                "properties": {"keep_as_construction":{"type":"boolean"}, "ignore_construction":{"type":"boolean"}},
            })
        );
    }
    let index =
        variants.iter().position(|v| v["properties"]["tool"]["const"] == "trim_corner").expect("corner operation");
    let added = variants.remove(index);
    let point = json!({"type":"object", "properties":{"u":{"type":"number"}, "v":{"type":"number"}}, "required":["u","v"], "additionalProperties":false});
    assert_eq!(
        added,
        json!({
            "type":"object", "additionalProperties":false,
            "properties": {
                "tool":{"type":"string","const":"trim_corner"},
                "a":{"type":"integer"}, "b":{"type":"integer"},
                "keep_a":point.clone(), "keep_b":point,
            },
            "required":["tool","a","b","keep_a","keep_b"]
        }),
        "only the declared corner operation extends the frozen schema"
    );
    let index = variants
        .iter()
        .position(|v| v["properties"]["tool"]["const"] == "trim_bounded")
        .expect("bounded trim operation");
    assert_eq!(
        variants.remove(index),
        json!({
            "type":"object", "additionalProperties":false,
            "properties": {
                "tool":{"type":"string","const":"trim_bounded"},
                "entity":{"type":"integer"}, "a":{"type":"integer"}, "b":{"type":"integer"},
                "outside":{"type":"boolean"},
            },
            "required":["tool","entity","a","b","outside"]
        }),
        "only the declared bounded trim operation extends the frozen schema"
    );
    let kinds = variants
        .iter_mut()
        .find(|v| v["properties"]["tool"]["const"] == "add")
        .unwrap()
        .pointer_mut("/properties/kind/anyOf")
        .and_then(Value::as_array_mut)
        .unwrap();
    let point = json!({"type":"object", "properties":{"u":{"type":"number"}, "v":{"type":"number"}}, "required":["u","v"], "additionalProperties":false});
    for (kind, fields) in [
        ("ellipse", &["center", "major", "minor"][..]),
        ("elliptic_arc", &["center", "major", "minor", "start", "end"][..]),
    ] {
        let index = kinds.iter().position(|v| v["properties"]["type"]["const"] == kind).unwrap();
        let mut properties = Map::new();
        properties.insert("type".into(), json!({"type":"string", "const":kind}));
        let mut required = vec![json!("type")];
        for field in fields {
            properties.insert((*field).into(), point.clone());
            required.push(json!(field));
        }
        assert_eq!(
            kinds.remove(index),
            json!({"type":"object", "additionalProperties":false, "properties":properties, "required":required}),
            "the declared ellipse schema must stay exact"
        );
    }
    let index = kinds.iter().position(|variant| variant["properties"]["type"]["const"] == "spline").unwrap();
    assert_eq!(
        kinds.remove(index),
        json!({
            "type":"object","additionalProperties":false,
            "properties": {
                "type":{"type":"string","const":"spline"},
                "mode":{"type":"string","enum":["fit","control"]},
                "points":{"type":"array","items":point,"minItems":1}
            },
            "required":["type","mode","points"]
        }),
        "the spline schema declares both modes without a fixed point limit"
    );
    let index = kinds.iter().position(|variant| variant["properties"]["type"]["const"] == "text").unwrap();
    assert_eq!(
        kinds.remove(index),
        json!({
            "type":"object", "additionalProperties":false,
            "properties":{
                "type":{"type":"string","const":"text"},
                "text":{"type":"object","additionalProperties":false,
                    "properties":{
                        "content":{"type":"string"},
                        "font":{"type":"string","enum":["inter_regular","inter_medium"]},
                        "position":point,
                        "height":{"type":"number"},
                        "angle":{"type":"number"},
                        "reflected":{"type":"boolean"}
                    },
                    "required":["content","font","position","height"]
                }
            },
            "required":["type","text"]
        }),
        "text declares its bundled fonts and editable baseline frame"
    );
}

fn before_inference_snaps(id: &str, current: &mut Value) {
    let variants = match id {
        "sketch_geometry" => current.pointer_mut("/tool/input/properties/operations/items/anyOf"),
        "propose" => current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .and_then(|lines| lines.iter_mut().find(|line| line["properties"]["op"]["const"] == "sketch_geometry"))
            .and_then(|line| line.pointer_mut("/properties/operations/items/anyOf")),
        _ => return,
    }
    .and_then(Value::as_array_mut)
    .expect("sketch operation variants");
    let index = variants
        .iter()
        .position(|v| v["properties"]["tool"]["const"] == "snapped_line")
        .expect("snapped line operation");
    let point = json!({"type":"object", "properties":{"u":{"type":"number"}, "v":{"type":"number"}}, "required":["u","v"], "additionalProperties":false});
    let filter = json!({"type":"string", "enum":["all", "point", "midpoint", "intersection", "on", "axes", "parallel", "perpendicular", "tangent", "none"]});
    assert_eq!(
        variants.remove(index),
        json!({
            "type":"object", "additionalProperties":false,
            "properties": {
                "tool":{"type":"string","const":"snapped_line"},
                "start":point.clone(), "end":point, "reach":{"type":"number"},
                "start_filter":filter.clone(), "end_filter":filter,
                "construction":{"type":"boolean"},
            },
            "required":["tool","start","end","reach"]
        }),
        "only the declared snapped line operation extends the frozen schema"
    );
}

fn before_composite_relations(id: &str, current: &mut Value) {
    let variants = match id {
        "sketch_geometry" => current.pointer_mut("/tool/input/properties/operations/items/anyOf"),
        "propose" => current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .and_then(|lines| lines.iter_mut().find(|line| line["properties"]["op"]["const"] == "sketch_geometry"))
            .and_then(|line| line.pointer_mut("/properties/operations/items/anyOf")),
        _ => return,
    }
    .and_then(Value::as_array_mut)
    .expect("sketch operation variants");
    let index = variants.iter().position(|v| v["properties"]["tool"]["const"] == "relate").expect("relation operation");
    let entity = json!({"type":"integer"});
    let point = json!({"type":"object", "additionalProperties":false,
        "properties":{"entity":entity,"index":{"type":"integer"}}, "required":["entity","index"]});
    let pair = |kind| {
        json!({"type":"object", "additionalProperties":false,
        "properties":{"type":{"type":"string","const":kind},"a":entity,"b":entity}, "required":["type","a","b"]})
    };
    let symmetric = |kind, member: &Value| {
        json!({"type":"object", "additionalProperties":false,
        "properties":{"type":{"type":"string","const":kind},"a":member,"b":member,"axis":entity}, "required":["type","a","b","axis"]})
    };
    assert_eq!(
        variants.remove(index),
        json!({
            "type":"object", "additionalProperties":false,
            "properties": {
                "tool":{"type":"string","const":"relate"},
                "relation":{"anyOf":[
                    pair("collinear"), pair("coradial"),
                    {"type":"object", "additionalProperties":false,
                     "properties":{"type":{"type":"string","const":"intersection"}, "point":point,"a":entity,"b":entity},
                     "required":["type","point","a","b"]},
                    symmetric("symmetric_points", &point), symmetric("symmetric_entities", &entity),
                    {"type":"object", "additionalProperties":false,
                     "properties":{"type":{"type":"string","const":"fix_entity"}, "entity":entity}, "required":["type","entity"]}
                ]}
            },
            "required":["tool","relation"]
        }),
        "only the declared relation requests extend the frozen schema"
    );
}

fn before_corner_finishing(id: &str, current: &mut Value) {
    let variants = match id {
        "sketch_geometry" => current.pointer_mut("/tool/input/properties/operations/items/anyOf"),
        "propose" => current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .and_then(|lines| lines.iter_mut().find(|line| line["properties"]["op"]["const"] == "sketch_geometry"))
            .and_then(|line| line.pointer_mut("/properties/operations/items/anyOf")),
        _ => return,
    }
    .and_then(Value::as_array_mut)
    .expect("sketch operation variants");
    let point = json!({"type":"object", "additionalProperties":false, "properties":{"u":{"type":"number"},"v":{"type":"number"}}, "required":["u","v"]});
    let size = json!({"anyOf":[
        {"type":"object", "additionalProperties":false, "properties":{"mode":{"type":"string","const":"distances"},"first":{"type":"number"},"second":{"type":"number"}}, "required":["mode","first","second"]},
        {"type":"object", "additionalProperties":false, "properties":{"mode":{"type":"string","const":"distance_angle"},"distance":{"type":"number"},"angle_degrees":{"type":"number"}}, "required":["mode","distance","angle_degrees"]}
    ]});
    for (tool, last, value) in [("fillet", "radius", json!({"type":"number"})), ("chamfer", "size", size)] {
        let index =
            variants.iter().position(|v| v["properties"]["tool"]["const"] == tool).expect("corner treatment operation");
        let mut properties = json!({"tool":{"type":"string","const":tool},"a":{"type":"integer"},"b":{"type":"integer"},"keep_a":point,"keep_b":point});
        properties[last] = value;
        assert_eq!(
            variants.remove(index),
            json!({"type":"object", "additionalProperties":false, "properties":properties, "required":["tool","a","b","keep_a","keep_b",last]})
        );
    }
    let index = variants.iter().position(|v| v["properties"]["tool"]["const"] == "split").expect("split operation");
    assert_eq!(
        variants.remove(index),
        json!({"type":"object", "additionalProperties":false,
        "properties":{"tool":{"type":"string","const":"split"},"entity":{"type":"integer"},"at":point,"second":point}, "required":["tool","entity","at"]})
    );
}

fn before_linked_offsets(id: &str, current: &mut Value) {
    let variants = match id {
        "sketch_geometry" => current.pointer_mut("/tool/input/properties/operations/items/anyOf"),
        "propose" => current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .and_then(|lines| lines.iter_mut().find(|line| line["properties"]["op"]["const"] == "sketch_geometry"))
            .and_then(|line| line.pointer_mut("/properties/operations/items/anyOf")),
        _ => return,
    }
    .and_then(Value::as_array_mut)
    .expect("sketch operation variants");
    let offset = variants.iter_mut().find(|v| v["properties"]["tool"]["const"] == "offset").unwrap();
    assert_eq!(offset["required"], json!(["tool", "entities", "distance"]));
    assert_eq!(
        offset["properties"].as_object_mut().unwrap().remove("options").unwrap(),
        json!({
            "type":"object", "additionalProperties":false, "required":[],
            "properties": {
                "chain":{"type":"boolean"}, "both_sides":{"type":"boolean"},
                "cap":{"type":"string", "enum":["none", "lines", "round"]},
                "make_base_construction":{"type":"boolean"},
            }
        })
    );
    let index = variants.iter().position(|v| v["properties"]["tool"]["const"] == "edit_offset").unwrap();
    assert_eq!(
        variants.remove(index),
        json!({
            "type":"object", "additionalProperties":false,
            "properties": {
                "tool":{"type":"string", "const":"edit_offset"}, "group":{"type":"integer"},
                "distance":{"type":"number"},
            }, "required":["tool", "group", "distance"]
        })
    );
}

fn before_fit_spline(id: &str, current: &mut Value) {
    let variants = match id {
        "sketch_geometry" => current.pointer_mut("/tool/input/properties/operations/items/anyOf"),
        "propose" => current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .and_then(|lines| lines.iter_mut().find(|line| line["properties"]["op"]["const"] == "sketch_geometry"))
            .and_then(|line| line.pointer_mut("/properties/operations/items/anyOf")),
        _ => return,
    }
    .and_then(Value::as_array_mut)
    .expect("sketch operation variants");
    let index = variants.iter().position(|v| v["properties"]["tool"]["const"] == "fit_spline").unwrap();
    assert_eq!(
        variants.remove(index),
        json!({
            "type":"object", "additionalProperties":false,
            "properties": {
                "tool":{"type":"string", "const":"fit_spline"},
                "entities":{"type":"array", "items":{"type":"integer"}, "minItems":1},
                "tolerance":{"type":"number"},
            }, "required":["tool", "entities"]
        }),
        "fit spline takes entities and an optional tolerance"
    );
}

fn before_selection_transforms(id: &str, current: &mut Value) {
    let variants = match id {
        "sketch_geometry" => current.pointer_mut("/tool/input/properties/operations/items/anyOf"),
        "propose" => current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .and_then(|lines| lines.iter_mut().find(|line| line["properties"]["op"]["const"] == "sketch_geometry"))
            .and_then(|line| line.pointer_mut("/properties/operations/items/anyOf")),
        _ => return,
    }
    .and_then(Value::as_array_mut)
    .expect("sketch operation variants");
    let point = json!({"type":"object", "additionalProperties":false,
        "properties":{"u":{"type":"number"},"v":{"type":"number"}}, "required":["u","v"]});
    let ids = json!({"type":"array", "items":{"type":"integer"}, "minItems":1});
    for (tool, fields, required) in [
        ("move", json!({"displacement":point}), vec!["tool", "entities", "displacement"]),
        ("copy", json!({"base":point,"displacement":point}), vec!["tool", "entities", "base", "displacement"]),
        (
            "rotate",
            json!({"center":point,"angle_degrees":{"type":"number"},"copy":{"type":"boolean"}}),
            vec!["tool", "entities", "center", "angle_degrees"],
        ),
        ("scale", json!({"base":point,"factor":{"type":"number"}}), vec!["tool", "entities", "base", "factor"]),
    ] {
        let mut properties = fields.as_object().unwrap().clone();
        properties.insert("tool".into(), json!({"type":"string","const":tool}));
        properties.insert("entities".into(), ids.clone());
        let index = variants.iter().position(|v| v["properties"]["tool"]["const"] == tool).expect(tool);
        assert_eq!(
            variants.remove(index),
            json!({"type":"object", "additionalProperties":false,
            "properties":properties,"required":required}),
            "only the declared transform extends the frozen schema"
        );
    }
}

fn before_circular_placement(id: &str, current: &mut Value) {
    let variants = match id {
        "sketch_geometry" => current.pointer_mut("/tool/input/properties/operations/items/anyOf"),
        "propose" => current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .and_then(|lines| lines.iter_mut().find(|line| line["properties"]["op"]["const"] == "sketch_geometry"))
            .and_then(|line| line.pointer_mut("/properties/operations/items/anyOf")),
        _ => return,
    }
    .and_then(Value::as_array_mut)
    .expect("sketch operation variants");
    for tool in ["perimeter_circle", "centrepoint_arc", "three_point_arc", "tangent_arc"] {
        let index = variants.iter().position(|v| v["properties"]["tool"]["const"] == tool).expect(tool);
        let added = variants.remove(index);
        assert_eq!(added["additionalProperties"], false);
        assert!(!added["required"].as_array().unwrap().contains(&json!("construction")));
    }
}

/// Linear patterns gained a second direction and left-out copies, and Slot became a
/// command with an agent verb. Pin both before comparing the older contract.
fn before_slots_and_grids(id: &str, current: &mut Value) {
    let grid = json!({
        "second_count": {"type": "number"},
        "second_direction": {"items": {"type": "number"}, "type": "array"},
        "second_spacing": {"type": "number"},
        "skip": {"items": {"items": {"type": "integer"}, "type": "array"}, "type": "array"},
    });
    let strip = |properties: &mut Value| {
        let properties = properties.as_object_mut().expect("the verb's properties");
        for (key, schema) in grid.as_object().unwrap() {
            assert_eq!(properties.remove(key).as_ref(), Some(schema), "{id}: {key}");
        }
    };
    match id {
        "linear_pattern" | "edit_pattern" => strip(current.pointer_mut("/tool/input/properties").unwrap()),
        "propose" => {
            let lines = current
                .pointer_mut("/tool/input/properties/commands/items/anyOf")
                .and_then(Value::as_array_mut)
                .expect("the proposal lines");
            let slot =
                lines.iter().position(|line| line["properties"]["op"]["const"] == "slot").expect("the slot line");
            lines.remove(slot);
            for line in lines.iter_mut() {
                if matches!(line["properties"]["op"]["const"].as_str(), Some("linear_pattern" | "edit_pattern")) {
                    strip(&mut line["properties"]);
                }
            }
        }
        "slot" => {
            assert_eq!((&current["agents"], &current["undo"]), (&json!("verb"), &json!("step")));
            assert_eq!(current["tool"]["name"], "slot");
            assert_eq!(current["availability"]["plate"]["enabled"], true, "Slot cuts a part");
            current["agents"] = json!("none");
            current["undo"] = json!("none");
            current["tool"] = Value::Null;
            current["availability"]["plate"]["enabled"] = json!(false);
        }
        _ => {}
    }
}

fn before_linked_mirror(id: &str, current: &mut Value) {
    let variants = match id {
        "sketch_geometry" => current.pointer_mut("/tool/input/properties/operations/items/anyOf"),
        "propose" => current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .and_then(|lines| lines.iter_mut().find(|line| line["properties"]["op"]["const"] == "sketch_geometry"))
            .and_then(|line| line.pointer_mut("/properties/operations/items/anyOf")),
        _ => return,
    }
    .and_then(Value::as_array_mut)
    .unwrap();
    let at = variants.iter().position(|v| v["properties"]["tool"]["const"] == "mirror_linked").unwrap();
    let point = json!({"type":"object", "additionalProperties":false, "properties":{"u":{"type":"number"},"v":{"type":"number"}}, "required":["u","v"]});
    assert_eq!(
        variants.remove(at),
        json!({"type":"object", "additionalProperties":false,
        "properties": {
            "tool":{"type":"string", "const":"mirror_linked"},
            "entities":{"type":"array", "items":{"type":"integer"}, "minItems":1},
            "axis":{"anyOf":[
                {"type":"object", "additionalProperties":false, "properties":{"type":{"type":"string","const":"entity"},"entity":{"type":"integer"}}, "required":["type","entity"]},
                {"type":"object", "additionalProperties":false, "properties":{"type":{"type":"string","const":"points"},"start":point,"end":point}, "required":["type","start","end"]}
            ]}
        },"required":["tool","entities","axis"]})
    );
}

fn before_retained_patterns(id: &str, current: &mut Value) {
    let variants = match id {
        "sketch_geometry" => current.pointer_mut("/tool/input/properties/operations/items/anyOf"),
        "propose" => current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .and_then(|lines| lines.iter_mut().find(|line| line["properties"]["op"]["const"] == "sketch_geometry"))
            .and_then(|line| line.pointer_mut("/properties/operations/items/anyOf")),
        _ => return,
    }
    .and_then(Value::as_array_mut)
    .expect("sketch operation variants");
    let point = json!({"type":"object", "additionalProperties":false, "properties":{"u":{"type":"number"},"v":{"type":"number"}}, "required":["u","v"]});
    let spec = json!({"anyOf":[
        {"type":"object", "additionalProperties":false,
         "properties":{"type":{"type":"string","const":"linear"},"step":point,"count":{"type":"integer"},
           "second":{"type":"object","additionalProperties":false,"properties":{"step":point,"count":{"type":"integer"}},"required":["step","count"]}},
         "required":["type","step","count"]},
        {"type":"object", "additionalProperties":false,
         "properties":{"type":{"type":"string","const":"circular"},"center":point,"angle_degrees":{"type":"number"},"count":{"type":"integer"},"total_angle":{"type":"boolean"}},
         "required":["type","center","angle_degrees","count"]}
    ]});
    let skipped = json!({"type":"array","items":{"type":"array","minItems":1,"items":{"type":"integer"}}});
    for (tool, input, value) in [
        ("pattern", "entities", json!({"type":"array","minItems":1,"items":{"type":"integer"}})),
        ("edit_pattern", "group", json!({"type":"integer"})),
    ] {
        let index = variants.iter().position(|v| v["properties"]["tool"]["const"] == tool).unwrap();
        let mut properties = json!({"tool":{"type":"string","const":tool},"spec":spec,"skipped":skipped});
        properties[input] = value;
        assert_eq!(
            variants.remove(index),
            json!({"type":"object","additionalProperties":false,"properties":properties,"required":["tool",input,"spec"]})
        );
    }
}

/// Retained polygons intentionally add two documented operations to direct sketch
/// tools and proposal lines. Pin both additions before comparing the older contract.
fn before_retained_polygons(id: &str, current: &mut Value) {
    let variants = match id {
        "sketch_geometry" => current.pointer_mut("/tool/input/properties/operations/items/anyOf"),
        "propose" => current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .and_then(|lines| lines.iter_mut().find(|line| line["properties"]["op"]["const"] == "sketch_geometry"))
            .and_then(|line| line.pointer_mut("/properties/operations/items/anyOf")),
        _ => return,
    }
    .and_then(Value::as_array_mut)
    .expect("sketch operation variants");
    let point = json!({"type":"object", "additionalProperties":false,
        "properties":{"u":{"type":"number"},"v":{"type":"number"}}, "required":["u","v"]});
    let mode = json!({"type":"string", "enum":["inscribed","circumscribed"]});
    for (tool, properties, required) in [
        (
            "regular_polygon",
            json!({"center":point,"point":point,"sides":{"type":"integer"},"mode":mode}),
            json!(["tool", "center", "point", "sides"]),
        ),
        (
            "edit_polygon",
            json!({"circle":{"type":"integer"},"sides":{"type":"integer"},"radius":{"type":"number"},"mode":mode}),
            json!(["tool", "circle", "sides", "radius", "mode"]),
        ),
    ] {
        let index = variants.iter().position(|v| v["properties"]["tool"]["const"] == tool).expect(tool);
        let mut properties = properties.as_object().unwrap().clone();
        properties.insert("tool".into(), json!({"type":"string","const":tool}));
        assert_eq!(
            variants.remove(index),
            json!({"type":"object","additionalProperties":false,"properties":properties,"required":required}),
            "only the documented retained polygon operation extends the frozen schema"
        );
    }
}

/// Wall thickness keeps numeric inputs and adds one clamped linear grade.
fn before_wall_thickness(id: &str, current: &mut Value) {
    const WALL_VERBS: [&str; 4] = ["shell", "edit_shell", "thicken", "edit_thicken"];

    fn restore(schema: &mut Value) {
        let thickness = schema.pointer_mut("/properties/thickness").expect("wall thickness input");
        let number = json!({"type":"number"});
        assert_eq!(
            *thickness,
            json!({"anyOf":[number, {
                "type":"object", "additionalProperties":false, "required":["linear"],
                "properties":{"linear":{
                    "type":"object", "additionalProperties":false,
                    "properties":{
                        "axis":{"type":"string","enum":["x","y","z"]},
                        "from":number, "to":number, "start":number, "end":number
                    },
                    "required":["axis","from","to","start","end"]
                }}
            }]}),
        );
        *thickness = number;
    }

    if id == "propose" {
        let variants = current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .expect("proposal variants");
        for op in WALL_VERBS {
            let schema = variants.iter_mut().find(|v| v["properties"]["op"]["const"] == op).expect(op);
            restore(schema);
        }
    } else if WALL_VERBS.contains(&id) {
        restore(&mut current["tool"]["input"]);
    }
}

fn before_distance_verbs(id: &str, current: &mut Value) {
    if id != "propose" {
        return;
    }
    let variants = current
        .pointer_mut("/tool/input/properties/commands/items/anyOf")
        .and_then(Value::as_array_mut)
        .expect("proposal variants");
    for (op, properties, required) in [
        ("offset", json!({"distance":{"type":"number"}}), json!(["op", "distance"])),
        (
            "edit_offset",
            json!({"feature":{"type":"string"},"distance":{"type":"number"}}),
            json!(["op", "feature", "distance"]),
        ),
        (
            "thicken",
            json!({"faces":{"type":"array","items":{"type":"string"}},"thickness":{"type":"number"},"side":{"type":"string"}}),
            json!(["op", "faces", "thickness", "side"]),
        ),
        (
            "edit_thicken",
            json!({"feature":{"type":"string"},"thickness":{"type":"number"},"side":{"type":"string"}}),
            json!(["op", "feature", "thickness", "side"]),
        ),
    ] {
        let mut properties = properties.as_object().unwrap().clone();
        properties.insert("op".into(), json!({"type":"string","const":op}));
        let index = variants.iter().position(|v| v["properties"]["op"]["const"] == op).expect(op);
        assert_eq!(
            variants.remove(index),
            json!({"type":"object","additionalProperties":false,"properties":properties,"required":required}),
            "the documented distance verbs extend the frozen proposal schema"
        );
    }
}

// The freeform verbs add two lines to the proposal schema.
fn before_form_verbs(id: &str, current: &mut Value) {
    if id != "propose" {
        return;
    }
    let variants = current
        .pointer_mut("/tool/input/properties/commands/items/anyOf")
        .and_then(Value::as_array_mut)
        .expect("proposal variants");
    for (op, required) in [("form", json!(["op"])), ("edit_form", json!(["op", "feature"]))] {
        let index = variants.iter().position(|v| v["properties"]["op"]["const"] == op).expect(op);
        assert_eq!(variants.remove(index)["required"], required, "{op}");
    }
}

fn before_feature_pattern_source(id: &str, current: &mut Value) {
    fn remove_source(schema: &mut Value) {
        assert_eq!(schema["properties"].as_object_mut().unwrap().remove("source"), Some(json!({"type":"string"})));
        assert!(!schema["required"].as_array().unwrap().contains(&json!("source")), "body patterns need no source");
    }
    match id {
        "linear_pattern" | "circular_pattern" | "edit_pattern" => remove_source(&mut current["tool"]["input"]),
        "propose" => {
            let variants = current
                .pointer_mut("/tool/input/properties/commands/items/anyOf")
                .and_then(Value::as_array_mut)
                .expect("proposal variants");
            for op in ["linear_pattern", "circular_pattern", "edit_pattern"] {
                let schema = variants.iter_mut().find(|v| v["properties"]["op"]["const"] == op).expect(op);
                remove_source(schema);
            }
        }
        _ => {}
    }
}

/// Draft gained an optional pull direction, and Edit draft optional pull and reverse.
/// Tool calls and recipes without them keep their meaning: pull along the neutral
/// plane's normal, and keep the saved choice on an edit.
fn before_draft_pull(id: &str, current: &mut Value) {
    fn remove_optional(schema: &mut Value, field: &str, kind: &str) {
        let removed = schema["properties"].as_object_mut().unwrap().remove(field);
        assert_eq!(removed, Some(json!({"type": kind})), "{field} is one optional {kind}");
        assert!(!schema["required"].as_array().unwrap().contains(&json!(field)), "{field} stays optional");
    }
    fn remove(op: &str, schema: &mut Value) {
        remove_optional(schema, "pull", "string");
        if op == "edit_draft" {
            remove_optional(schema, "reverse", "boolean");
        }
    }
    match id {
        "draft" | "edit_draft" => remove(id, &mut current["tool"]["input"]),
        "propose" => {
            let variants = current
                .pointer_mut("/tool/input/properties/commands/items/anyOf")
                .and_then(Value::as_array_mut)
                .expect("proposal variants");
            for op in ["draft", "edit_draft"] {
                let schema = variants.iter_mut().find(|v| v["properties"]["op"]["const"] == op).expect(op);
                remove(op, schema);
            }
        }
        _ => {}
    }
}

fn before_shape_options(id: &str, current: &mut Value) {
    let remove = |verb: &str, schema: &mut Value| {
        let properties = schema["properties"].as_object_mut().unwrap();
        match verb {
            "loft" | "edit_loft" => {
                let rails = properties.remove("rails").expect("guide paths");
                assert_eq!(rails["items"]["required"], json!(["start"]));
            }
            "extrude" | "cut" => {
                assert_eq!(properties.remove("taper"), Some(json!({"type":"number"})));
                if verb == "extrude" {
                    assert_eq!(
                        properties.remove("merge"),
                        Some(json!({"type":"boolean"})),
                        "merge is one optional flag"
                    );
                    assert!(!schema["required"].as_array().unwrap().contains(&json!("merge")), "merge stays optional");
                }
            }
            "revolve" => {
                let added = ["cut", "merge"].map(|added| (added, properties.remove(added)));
                for (added, flag) in added {
                    assert_eq!(flag, Some(json!({"type":"boolean"})), "{added} is one optional flag");
                    assert!(!schema["required"].as_array().unwrap().contains(&json!(added)), "{added} stays optional");
                }
            }
            _ => {}
        }
    };
    if id == "propose" {
        let lines = current.pointer_mut("/tool/input/properties/commands/items/anyOf").unwrap().as_array_mut().unwrap();
        for line in lines {
            let op = line["properties"]["op"]["const"].as_str().unwrap().to_owned();
            remove(&op, line);
        }
    } else if matches!(id, "loft" | "edit_loft" | "extrude" | "cut" | "revolve") {
        remove(id, &mut current["tool"]["input"]);
    }
}

fn before_loft_verbs(id: &str, current: &mut Value) {
    if id != "propose" {
        return;
    }
    let variants = current
        .pointer_mut("/tool/input/properties/commands/items/anyOf")
        .and_then(Value::as_array_mut)
        .expect("proposal variants");
    let profiles = json!({"type":"array","items":{"type":"string"},"minItems":1});
    let shape = json!({"type":"string","enum":["ruled","smooth"]});
    for (op, required) in
        [("loft", json!(["op", "profiles"])), ("edit_loft", json!(["op", "feature", "profiles", "shape"]))]
    {
        let mut properties = json!({"op":{"type":"string","const":op},"profiles":profiles,"shape":shape});
        if op == "edit_loft" {
            properties["feature"] = json!({"type":"string"});
        }
        let index = variants.iter().position(|v| v["properties"]["op"]["const"] == op).expect(op);
        assert_eq!(
            variants.remove(index),
            json!({
                "type":"object", "additionalProperties":false, "properties":properties, "required":required
            }),
            "the documented Loft verbs extend the frozen proposal schema"
        );
    }
}

// Check the added inputs before comparing the rest of the frozen command contract.
fn before_ridealong_inputs(id: &str, current: &mut Value) {
    fn restore(op: &str, schema: &mut Value) {
        if !matches!(op, "chamfer" | "edit_chamfer" | "lattice" | "edit_lattice") {
            return;
        }
        let required = schema["required"].as_array().expect("required inputs");
        let added = if op.contains("chamfer") { "other_distance" } else { "cell" };
        if op != "lattice" {
            assert!(!required.contains(&json!(added)), "{op}: {added} stays optional");
        }
        let properties = schema["properties"].as_object_mut().expect("input properties");
        if op.contains("chamfer") {
            assert_eq!(properties.remove(added), Some(json!({"type":"number"})));
        } else {
            assert_eq!(
                properties.remove(added),
                Some(json!({"type":"string","enum":["cubic","body_centred","face_centred","octet"]}))
            );
            if op == "lattice" {
                properties.insert("cell".into(), json!({"type":"string","const":"cubic"}));
            }
        }
    }
    if id == "propose" {
        let variants = current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .expect("proposal variants");
        for schema in variants {
            let op = schema["properties"]["op"]["const"].as_str().expect("operation").to_owned();
            restore(&op, schema);
        }
    } else if let Some(schema) = current.pointer_mut("/tool/input") {
        restore(id, schema);
    }
}

/// Hole and Edit hole gained an optional thread, Edit hole an optional `plain`, and the
/// diameter of both became optional: a threaded hole's is its tap drill, and an edit
/// keeps the one it has. A call that gives the diameter keeps its meaning.
fn before_hole_thread(id: &str, current: &mut Value) {
    fn restore(op: &str, schema: &mut Value) {
        if !matches!(op, "hole" | "edit_hole") {
            return;
        }
        let properties = schema["properties"].as_object_mut().expect("hole inputs");
        assert_eq!(
            properties.remove("thread"),
            Some(json!({
                "type": "object", "additionalProperties": false,
                "properties": {"size": {"type": "number"}, "pitch": {"type": "number"},
                    "class": {"type": "string"}, "length": {"type": "number"}},
                "required": ["size"],
            })),
            "{op}: a thread is a size, and optionally its pitch, class and length"
        );
        if op == "edit_hole" {
            assert_eq!(properties.remove("plain"), Some(json!({"type": "boolean"})), "plain is one optional boolean");
        }
        let required = schema["required"].as_array_mut().expect("required inputs");
        assert!(
            !required.iter().any(|field| ["thread", "plain", "diameter"].contains(&field.as_str().unwrap_or_default())),
            "{op}: the thread, plain and the diameter stay optional"
        );
        required.push(json!("diameter"));
    }
    if id == "propose" {
        let variants = current
            .pointer_mut("/tool/input/properties/commands/items/anyOf")
            .and_then(Value::as_array_mut)
            .expect("proposal variants");
        for schema in variants {
            let op = schema["properties"]["op"]["const"].as_str().expect("operation").to_owned();
            restore(&op, schema);
        }
    } else if let Some(schema) = current.pointer_mut("/tool/input") {
        restore(id, schema);
    }
}

fn before_print_accuracy(id: &str, current: &mut Value) {
    if !["export_stl", "export_3mf", "export_obj"].contains(&id) {
        return;
    }
    let input = current.pointer_mut("/tool/input").expect("mesh export inputs");
    assert!(!input["required"].as_array().unwrap().iter().any(|field| field == "accuracy_mm"));
    let added = input["properties"].as_object_mut().unwrap().remove("accuracy_mm").expect("mesh export accuracy");
    assert_eq!(added, json!({"type": "number"}), "print accuracy is one optional number");
}

/// Measure entity also answers how far a face leans from the pull.
fn before_draft_quantity(id: &str, current: &mut Value) {
    if id == "measure_entity" {
        let quantities = current.pointer_mut("/tool/input/properties/quantity/enum").expect("its quantities");
        assert_eq!(*quantities, json!(["midpoint", "draft"]));
        *quantities = json!(["midpoint"]);
    }
}

/// Projected and Detail gained agent tools: the canvas tools are as they were.
fn before_agent_derived_views(id: &str, current: &mut Value) {
    let params: &[&str] = match id {
        "drawing_projected" => &["direction", "view"],
        "drawing_detail" => &["center", "factor", "radius", "view"],
        _ => return,
    };
    assert_eq!((current["agents"].as_str(), current["undo"].as_str()), (Some("mcp"), Some("step")), "{id}");
    assert_eq!(current["tool"]["name"], id);
    let mut keys: Vec<&str> =
        current["tool"]["input"]["properties"].as_object().expect("tool inputs").keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, params, "{id}'s inputs");
    current["agents"] = json!("app");
    current["undo"] = json!("none");
    current["tool"] = Value::Null;
}

/// New part and Open answer in a drawing and an assembly too, where their keys were dead.
fn before_new_and_open_everywhere(id: &str, current: &mut Value) {
    if !matches!(id, "new_part" | "open") {
        return;
    }
    assert_eq!(current["workspace"], "Both", "{id}");
    current["workspace"] = json!("Part");
    for key in current["keys"].as_array_mut().expect("its keys") {
        assert_eq!(key["scope"], "App", "{id}");
        key["scope"] = json!("Part");
    }
    assert_eq!(current["availability"]["assembly"]["offered"], true, "{id}");
    current["availability"]["assembly"]["offered"] = json!(false);
}

fn baseline() -> Value {
    serde_json::from_str(include_str!("fixtures/ribbon_registry/baseline.json")).expect("the frozen contract")
}

/// A tab's panels with their command ids, as the ribbon reads them.
fn panels(tab: Tab) -> Vec<(&'static str, Vec<&'static str>)> {
    commands::ribbon(tab).into_iter().map(|(p, items)| (p, items.iter().map(|(c, _)| c.id).collect())).collect()
}

fn tab_called(label: &str) -> Tab {
    Tab::all().into_iter().find(|t| t.label() == label).unwrap_or_else(|| panic!("no tab called {label}"))
}

/// A tab holds exactly these groups in this order, with exactly these commands.
fn holds(tab: &str, groups: &[(&str, &[&str])]) {
    let found = panels(tab_called(tab));
    let names: Vec<&str> = found.iter().map(|(name, _)| *name).collect();
    let wanted: Vec<&str> = groups.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, wanted, "the groups of {tab}");
    for ((name, ids), (_, expected)) in found.iter().zip(groups) {
        let mut ids = ids.clone();
        let mut expected = expected.to_vec();
        ids.sort_unstable();
        expected.sort_unstable();
        assert_eq!(ids, expected, "{tab} > {name}");
    }
}

#[test]
fn command_ids_shortcuts_agent_schemas_and_availability_stay_compatible() {
    let _case = ribbon::case("u1");

    // The new tabs and groups come first: on main this is what fails.
    holds(
        "Solid",
        &[
            ("Sketch", &["sketch"]),
            ("Create", &["extrude", "revolve", "sweep", "loft", "new_body", "standard_part", "freeform"]),
            ("Remove", &["cut", "hole", "slot"]),
            (
                "Modify",
                &[
                    "fillet",
                    "chamfer",
                    "shell",
                    "draft",
                    "lattice",
                    "gyroid",
                    "split",
                    "imprint",
                    "extend_surface",
                    "wrap",
                    "fill",
                    "bend",
                    "twist",
                    "offset",
                    "thicken",
                    "combine",
                    "thread",
                ],
            ),
            ("Pattern", &["linear_pattern", "circular_pattern", "mirror"]),
            ("Reference", &["reference_plane"]),
            ("Sheet metal", &["base_flange", "edge_flange", "flatten", "export_flat_dxf"]),
            ("Plastic", &["parting_plane", "rib", "boss", "lip", "snap_hook"]),
        ],
    );
    holds(
        "Sketch",
        &[
            ("Sketch", &["sketch", "exit_sketch"]),
            (
                "Draw",
                &[
                    "sketch_line",
                    "sketch_centreline",
                    "sketch_circle",
                    "sketch_perimeter_circle",
                    "sketch_ellipse",
                    "sketch_partial_ellipse",
                    "sketch_fit_spline",
                    "sketch_control_spline",
                    "sketch_text",
                    "sketch_rectangle",
                    "sketch_centre_rectangle",
                    "sketch_three_point_corner_rectangle",
                    "sketch_three_point_centre_rectangle",
                    "sketch_parallelogram",
                    "sketch_arc",
                    "sketch_three_point_arc",
                    "sketch_tangent_arc",
                    "sketch_slot",
                    "sketch_centrepoint_slot",
                    "sketch_three_point_arc_slot",
                    "sketch_centrepoint_arc_slot",
                    "sketch_point",
                ],
            ),
            (
                "Modify",
                &[
                    "sketch_polygon",
                    "sketch_trim",
                    "sketch_fillet",
                    "sketch_chamfer",
                    "sketch_split",
                    "sketch_extend",
                    "sketch_convert",
                    "sketch_silhouette",
                    "sketch_unlink",
                    "sketch_offset",
                    "sketch_fit_curve",
                    "sketch_mirror",
                    "sketch_linear_pattern",
                    "sketch_circular_pattern",
                ],
            ),
            ("Transform", &["sketch_move", "sketch_copy", "sketch_rotate", "sketch_scale"]),
            ("Constrain", &["smart_dimension", "relations", "construction"]),
            ("Display", &["sketch_shading", "sketch_dimensions", "sketch_grid_snap"]),
            ("View", &["normal_to"]),
            ("Create", &["extrude", "cut", "revolve", "sweep", "loft", "wrap", "base_flange"]),
        ],
    );
    holds(
        "Inspect",
        &[
            ("Measure", &["measure", "mass_properties", "material"]),
            ("Annotate", &["manufacturing_package"]),
            ("Check", &["check", "section"]),
            ("Surface quality", &["draft_check"]),
        ],
    );
    let view: Vec<&str> = panels(tab_called("View")).iter().map(|(name, _)| *name).collect();
    assert_eq!(view, ["Orientation", "Display", "Projection", "Panels"]);
    for tab in Tab::all() {
        let mut seen = HashSet::new();
        for id in panels(tab).into_iter().flat_map(|(_, ids)| ids) {
            assert!(seen.insert(id), "{id} is on {} twice", tab.label());
        }
    }

    // The tabs by their stable names, whatever they read.
    let tabs: Vec<&str> = RibbonTab::ALL.iter().map(|t| t.id()).collect();
    assert_eq!(tabs, ["solid", "sketch", "assembly", "inspect", "view"]);

    // Every command as main left it.
    let (frozen, now) = (baseline(), observed());
    let rows = frozen["commands"].as_object().expect("the frozen commands");
    let part_entry = AppState::new(ribbon::blank());
    for (id, row) in rows {
        // These had a tile and did nothing.
        let idle = ["reference_axis", "reference_point", "drawing_line_styles", "drawing_print"];
        if idle.contains(&id.as_str()) {
            assert!(commands::get(id).is_none(), "{id} comes back with an action, and then leaves this list");
            continue;
        }
        if id == "reference_plane" {
            let plane = commands::get(id).unwrap();
            assert!(matches!(plane.agents, Agents::Verb));
            assert_eq!(plane.undo, commands::Undo::Step);
            assert!(plane.is_enabled(&AppState::new(ribbon::blank())));
            continue;
        }
        let current = now["commands"].get(id).unwrap_or_else(|| panic!("{id} is gone"));
        let mut current = configuration_registry::before_configurations(id, current, plain);
        before_all_faces(id, &mut current);
        before_trim_modes(id, &mut current);
        before_inference_snaps(id, &mut current);
        before_composite_relations(id, &mut current);

        before_corner_finishing(id, &mut current);
        before_selection_transforms(id, &mut current);
        before_linked_offsets(id, &mut current);
        before_fit_spline(id, &mut current);
        before_linked_mirror(id, &mut current);
        before_retained_patterns(id, &mut current);
        before_retained_polygons(id, &mut current);
        before_circular_placement(id, &mut current);
        before_shape_options(id, &mut current);
        before_loft_verbs(id, &mut current);
        before_ridealong_inputs(id, &mut current);
        before_wall_thickness(id, &mut current);
        before_distance_verbs(id, &mut current);
        before_form_verbs(id, &mut current);
        before_feature_pattern_source(id, &mut current);
        before_draft_pull(id, &mut current);
        before_hole_thread(id, &mut current);
        before_print_accuracy(id, &mut current);
        before_agent_derived_views(id, &mut current);
        before_slots_and_grids(id, &mut current);
        before_draft_quantity(id, &mut current);
        before_new_and_open_everywhere(id, &mut current);
        if id == "check" {
            assert_eq!(current["agents"], "app", "Precision opens its own window");
            current["agents"] = row["agents"].clone();
            for (fixture, availability) in current["availability"].as_object_mut().unwrap() {
                let measures = matches!(fixture.as_str(), "plate" | "assembly");
                assert_eq!(availability["enabled"], measures, "{fixture}: there is a body to measure");
                assert_eq!(availability["offered"], true, "Precision measures a part and an assembly");
                *availability = row["availability"][fixture].clone();
            }
            assert_eq!(current["workspace"], "Model");
            current["workspace"] = row["workspace"].clone();
        }
        if [
            "view_isometric",
            "view_front",
            "view_top",
            "view_right",
            "view_back",
            "view_left",
            "view_bottom",
            "display_shaded_edges",
            "display_shaded",
            "display_wireframe",
            "orthographic",
            "scene_white",
            "scene_studio",
            "scene_faded",
            "scene_spot",
            "scene_graphite",
        ]
        .contains(&id.as_str())
        {
            assert_eq!(
                current["availability"]["assembly"]["offered"], true,
                "3D view commands are available in assemblies"
            );
            assert_eq!(current["workspace"], "Model");
            current["workspace"] = row["workspace"].clone();
            current["availability"]["assembly"]["offered"] = row["availability"]["assembly"]["offered"].clone();
        }
        if ["drawing_chamfer_dimension", "drawing_centreline", "drawing_weld", "drawing_hole_table"]
            .contains(&id.as_str())
        {
            assert_eq!(current["agents"], "app");
            assert!(matches!(
                commands::get(id).unwrap().action.unwrap()(&part_entry),
                AppAction::Drawing(soliddraft_app::drawing::DrawingAction::SetTool(_))
            ));
            current["agents"] = row["agents"].clone();
        }
        if ["drawing_check_sheet", "drawing_propose_dimensions", "drawing_find_issues", "drawing_explain"]
            .contains(&id.as_str())
        {
            assert!(commands::get(id).unwrap().action.is_some(), "drawing AI commands open the session");
            current["agents"] = row["agents"].clone();
            for (fixture, observed) in current["availability"].as_object_mut().unwrap() {
                observed["enabled"] = row["availability"][fixture]["enabled"].clone();
            }
        }
        if id == "draft_check" {
            assert_eq!((&current["agents"], &current["tool"]["name"]), (&json!("mcp"), &json!(id)));
            assert_eq!(current["availability"]["plate"]["enabled"], true, "Draft check opens its window");
            for field in ["agents", "tool"] {
                current[field] = row[field].clone();
            }
            current["availability"]["plate"]["enabled"] = row["availability"]["plate"]["enabled"].clone();
        }
        if id == "section" {
            assert_eq!(current["agents"], "app", "Section opens display-only inspection");
            assert!(commands::get(id).unwrap().action.is_some());
            assert_eq!(current["availability"]["plate"]["enabled"], true);
            current["agents"] = row["agents"].clone();
            current["availability"]["plate"]["enabled"] = row["availability"]["plate"]["enabled"].clone();
        }
        if id == "relations" {
            assert_eq!(current["agents"], "app", "Relations is now an interactive sketch command");
            current["agents"] = row["agents"].clone();
        }
        if let Some(key) = match id.as_str() {
            "sketch_trim" => Some("T"),
            "sketch_offset" => Some("O"),
            "sketch_move" => Some("M"),
            _ => None,
        } {
            assert_eq!(current["keys"], json!([{"scope": "Sketch", "chord": key, "while_typing": false}]));
            current["keys"] = row["keys"].clone();
        }
        if id == "extrude" {
            // It works in an open sketch too, so its key does.
            assert_eq!(current["keys"], json!([{"scope": "Part", "chord": "E", "while_typing": false}]));
            current["keys"] = row["keys"].clone();
        }
        if id == "sweep" {
            assert_eq!(current["agents"], "verb");
            assert_eq!(current["undo"], "step");
            assert_eq!(current["tool"]["name"], "sweep");
            // Sweep gained a tool and history; its other ribbon contracts stay frozen.
            for field in ["agents", "undo", "tool"] {
                current[field] = row[field].clone();
            }
        }
        if id == "loft" {
            assert_eq!(current["agents"], "verb");
            assert_eq!(current["undo"], "step");
            assert_eq!(
                current["tool"],
                json!({
                    "name":"loft", "input":{
                        "type":"object", "additionalProperties":false, "required":["profiles"],
                        "properties":{
                            "profiles":{"type":"array","items":{"type":"string"},"minItems":1},
                            "shape":{"type":"string","enum":["ruled","smooth"]}
                        }
                    }
                })
            );
            // Loft gained a tool, document history and an enabled profile editor.
            for field in ["agents", "undo", "tool"] {
                current[field] = row[field].clone();
            }
            for fixture in ["blank", "sketch", "plate", "assembly"] {
                assert_eq!(current["availability"][fixture]["enabled"], true);
                current["availability"][fixture]["enabled"] = row["availability"][fixture]["enabled"].clone();
            }
        }
        if (id.starts_with("sketch_") || id == "smart_dimension")
            && commands::get(id)
                .and_then(|c| c.action)
                .is_some_and(|action| matches!(action(&part_entry), AppAction::SketchTool(_)))
        {
            for fixture in ["blank", "sketch", "plate", "assembly"] {
                assert_eq!(
                    current["availability"][fixture]["enabled"],
                    fixture != "assembly",
                    "Edit Suite sketch tools start a sketch on part documents"
                );
                current["availability"][fixture]["enabled"] = row["availability"][fixture]["enabled"].clone();
            }
        }
        // A profile feature with no sketch selected asks for one, so it no longer waits
        // for a selection, as Extrude never did. Cut still needs a body.
        let asks_for_sketch: &[&str] = match id.as_str() {
            "revolve" | "sweep" => &["blank", "sketch", "plate", "assembly"],
            "cut" => &["plate"],
            _ => &[],
        };
        for fixture in asks_for_sketch {
            assert_eq!(current["availability"][fixture]["enabled"], true, "{id} starts on {fixture}");
            current["availability"][fixture]["enabled"] = row["availability"][fixture]["enabled"].clone();
        }
        // Balloon and BOM arrived with drawings of assemblies: the app runs them there.
        if matches!(id.as_str(), "drawing_balloon" | "drawing_bom") {
            assert_eq!((row["agents"].as_str(), current["agents"].as_str()), (Some("none"), Some("app")));
            current["agents"] = row["agents"].clone();
        }
        // The assistant reads the selection in model_summary, and MCP clients keep the tool.
        if id == "selection" {
            assert_eq!((row["agents"].as_str(), current["agents"].as_str()), (Some("tool"), Some("mcp")));
            current["agents"] = row["agents"].clone();
        }
        // S opens the shortcut menu in every workspace: a command that had S gives it up
        // and keeps every other key.
        if let (Some(was), Some(now)) = (row["keys"].as_array(), current["keys"].as_array()) {
            let without_s: Vec<_> = was.iter().filter(|key| key["chord"] != "S").cloned().collect();
            if without_s.len() < was.len() && *now == without_s {
                current["keys"] = row["keys"].clone();
            }
        }
        assert_eq!(&current, row, "{id} changed");
    }
    for list in ["agent_tools", "verbs"] {
        for name in frozen[list].as_array().expect("a frozen list") {
            assert!(now[list].as_array().unwrap().contains(name), "{list} lost {name}");
        }
    }

    // The relocated operations are still the same tools, and two checks stay two.
    for id in [
        "extrude",
        "cut",
        "fillet",
        "chamfer",
        "shell",
        "draft",
        "offset",
        "thicken",
        "linear_pattern",
        "circular_pattern",
        "mirror",
        "measure",
        "mass_properties",
    ] {
        let command = commands::get(id).unwrap_or_else(|| panic!("{id} is gone"));
        assert!(command.agents.has_tool(), "{id} keeps its tool");
        assert_eq!(command.tool_spec().name, id, "{id} keeps its name");
    }
    let history = History::default();
    let part = Context::default();
    let first = |query: &str, context: Context| commands::search_here(query, &history, context)[0].command.id;
    assert_eq!(first("check", part), "check");
    assert_eq!(first("check model", part), "check_model");
    let check = commands::get("check").unwrap();
    let state = AppState::new(ribbon::blank());
    assert!(check.action_now(&state).is_none(), "a blank part has nothing to measure");
    assert_ne!(check.tip(&state), "Coming soon");
    assert!(commands::get("check_model").unwrap().action.is_some());

    // What left the part's ribbon can still be found where it works.
    let drawing = Context { drawing: true, ..Default::default() };
    let assembly = Context { assembly: true, ..Default::default() };
    for (id, contexts) in [
        ("make_drawing", &[part][..]),
        ("show_drawing", &[part]),
        ("ask", &[part, drawing, assembly]),
        ("check_model", &[part]),
        ("explain", &[part]),
        ("summarise", &[part]),
        ("find_issues", &[part]),
        ("provider_settings", &[part]),
        ("auto_apply", &[part]),
        ("undo", &[part, drawing, assembly]),
        ("redo", &[part, drawing, assembly]),
    ] {
        let label = commands::get(id).unwrap_or_else(|| panic!("{id} is gone")).label;
        for context in contexts {
            let found = commands::search_here(label, &history, *context);
            assert!(found.iter().any(|m| m.command.id == id), "searching {label} finds {id} in {context:?}");
        }
    }
}
