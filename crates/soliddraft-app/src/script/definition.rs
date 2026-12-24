//! A feature's saved definition with everything it refers to by name.
//!
//! `part.draw` and `part.add` take these. In a definition a face is
//! `{ face_named: "Plate · End cap" }` and a feature `{ feature_named: "Sketch1" }`, so a
//! script reads the same in any part.

use serde_json::{Map, Value, json};
use soliddraft_model as model;

use crate::command_tools::{Run, face_by_name, face_ref_by_name, name_of_piece, sketch_plane};
use crate::document::{Command, Document, FaceRef, FeatureId, app_id, model_id};
use crate::sketch::{ORIGIN, Sketch};

const FACE: &str = "face_named";

/// Runs `task` with this part's features written and read by name.
fn by_name<T>(doc: &Document, task: impl FnOnce() -> T) -> T {
    let names = doc.features.iter().map(|f| (model_id(f.id), f.name.clone())).collect();
    model::with_feature_names(names, task)
}

/// The name of the face a saved reference finds in the part as it stands.
pub(super) fn face_name(doc: &Document, face: &FaceRef) -> Option<String> {
    let model = doc.model();
    let bodies = model.live_bodies();
    let found = bodies.iter().find_map(|(_, body)| {
        // A face that a cut has divided is all of its pieces, and goes by the first one's name.
        let pieces = || model.resolve_face_pieces(face, *body).ok()?.first().copied();
        model.resolve_face(face, *body).ok().or_else(pieces)
    })?;
    name_of_piece(doc, found)
}

/// A definition as saved, with names in place of what it refers to.
fn named(doc: &Document, definition: &impl serde::Serialize) -> Result<Value, String> {
    by_name(doc, || faces_named(doc, serde_json::to_value(definition).map_err(|e| e.to_string())?))
}

fn faces_named(doc: &Document, value: Value) -> Result<Value, String> {
    Ok(match value {
        Value::Object(fields) => {
            let reference = ["feature", "generator", "fingerprint"].iter().all(|key| fields.contains_key(*key));
            if reference && let Ok(face) = serde_json::from_value::<FaceRef>(Value::Object(fields.clone())) {
                let name = face_name(doc, &face).ok_or_else(|| {
                    format!("{} can't be found.", if face.label.is_empty() { "A face it uses" } else { &face.label })
                })?;
                return Ok(json!({ FACE: name }));
            }
            let fields = fields.into_iter().map(|(key, value)| faces_named(doc, value).map(|value| (key, value)));
            Value::Object(fields.collect::<Result<_, _>>()?)
        }
        Value::Array(items) => items.into_iter().map(|item| faces_named(doc, item)).collect::<Result<_, _>>()?,
        plain => plain,
    })
}

/// The definition [`named`] wrote, for this part.
fn resolved<T: serde::de::DeserializeOwned>(doc: &Document, value: Value) -> Result<T, String> {
    let value = faces_resolved(doc, value)?;
    by_name(doc, || serde_json::from_value(value)).map_err(|e| format!("the definition can't be read: {e}"))
}

fn faces_resolved(doc: &Document, value: Value) -> Result<Value, String> {
    Ok(match value {
        Value::Object(fields) => {
            if let (1, Some(name)) = (fields.len(), fields.get(FACE).and_then(Value::as_str)) {
                let id = face_by_name(doc, name).ok_or_else(|| format!("no face named `{name}`"))?;
                let face = doc.face_ref(id).map_or_else(|| face_ref_by_name(doc, name), Ok)?;
                return serde_json::to_value(face).map_err(|e| e.to_string());
            }
            let fields = fields.into_iter().map(|(key, value)| faces_resolved(doc, value).map(|value| (key, value)));
            Value::Object(fields.collect::<Result<_, _>>()?)
        }
        Value::Array(items) => items.into_iter().map(|item| faces_resolved(doc, item)).collect::<Result<_, _>>()?,
        plain => plain,
    })
}

/// What `part.add` takes for a definition.
pub(super) fn add_input(doc: &Document, kind: &model::FeatureKind, body: u32) -> Result<Value, String> {
    let mut input = json!({ "definition": named(doc, kind)? });
    // Without it the feature goes in the body worked on last.
    if body > 0 || doc.active_body != 0 {
        input["body"] = json!(body + 1);
    }
    Ok(input)
}

/// Runs `part.add`.
pub(crate) fn add(doc: &mut Document, definition: &Value, body: Option<u32>) -> Result<FeatureId, String> {
    let kind: model::FeatureKind = resolved(doc, definition.clone())?;
    let body = body.map(|body| body.checked_sub(1).ok_or("bodies count from 1")).transpose()?;
    doc.add_definition(kind, body)
}

/// The plane of a sketch as `sketch` and `draw` take it: its name and the distance from it.
pub(super) fn plane_name(doc: &Document, plane: &model::SketchPlane) -> Option<(String, f64)> {
    let name = match plane {
        model::SketchPlane::Datum { datum, .. } => match datum {
            model::DatumPlane::Top => "top".to_owned(),
            model::DatumPlane::Front => "front".to_owned(),
            model::DatumPlane::Right => "right".to_owned(),
        },
        model::SketchPlane::Feature { feature, .. } => doc.feature(app_id(*feature))?.name.clone(),
        model::SketchPlane::Face { face } | model::SketchPlane::FaceOffset { face, .. } => face_name(doc, face)?,
        model::SketchPlane::Context { .. } => return None,
    };
    Some((name, plane.offset()))
}

/// What `part.draw` takes for a sketch.
pub(super) fn draw_input(doc: &Document, feature: &model::SketchFeature) -> Result<Value, String> {
    let (plane, offset) = plane_name(doc, &feature.plane).ok_or("its plane can't be named")?;
    let Value::Object(mut input) = named(doc, &feature.sketch)? else {
        return Err("the sketch can't be read".into());
    };
    input.retain(|key, _| !key.starts_with("next_"));
    if let Some(Value::Array(entities)) = input.get_mut("entities") {
        entities.retain(|entity| entity["id"] != json!(ORIGIN));
        for entity in entities.iter_mut().filter_map(Value::as_object_mut) {
            if entity.get("construction") == Some(&json!(false)) {
                entity.remove("construction");
            }
        }
    }
    input.insert("plane".into(), json!(plane));
    if offset != 0.0 {
        input.insert("offset".into(), json!(offset));
    }
    Ok(Value::Object(input))
}

/// Runs `part.draw`.
pub(crate) fn draw(
    doc: &mut Document,
    run: &mut Run,
    plane: &str,
    offset: f64,
    drawn: &Map<String, Value>,
) -> Result<FeatureId, String> {
    let at = sketch_plane(doc, plane, offset)?;
    let mut drawn = drawn.clone();
    let origin = Sketch::new().entities.remove(0);
    let entities = drawn.entry("entities").or_insert_with(|| json!([]));
    let entities = entities.as_array_mut().ok_or("entities is a list")?;
    entities.insert(0, serde_json::to_value(origin).map_err(|e| e.to_string())?);
    let after = |items: Option<&Value>| {
        let ids = items.and_then(Value::as_array).into_iter().flatten().filter_map(|item| item["id"].as_u64());
        json!(ids.max().unwrap_or(0) + 1)
    };
    let (entity, constraint) = (after(drawn.get("entities")), after(drawn.get("constraints")));
    drawn.insert("next_entity".into(), entity);
    drawn.insert("next_constraint".into(), constraint);
    if let Some(patterns) = drawn.get("patterns") {
        let next = after(Some(patterns));
        drawn.insert("next_pattern".into(), next);
    }
    drawn.entry("constraints").or_insert_with(|| json!([]));
    let sketch: Sketch = resolved(doc, Value::Object(drawn))?;
    let id = run.apply(doc, Command::AddSketch { plane: at })?.ok_or("the sketch was not created")?;
    run.apply(doc, Command::EditSketch { id, sketch })?;
    Ok(id)
}

/// Keys whose values say nothing about the shape: words for people, checks on a
/// reference, and counters.
const ASIDE: [&str; 6] = ["label", "fingerprint", "next_entity", "next_constraint", "next_pattern", "record"];

/// A definition without what says nothing about the shape, and picks in one order.
pub(super) fn plain(kind: &impl serde::Serialize) -> Value {
    fn strip(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                fields.retain(|key, _| !ASIDE.contains(&key.as_str()));
                fields.values_mut().for_each(strip);
                for key in ["edges", "faces"] {
                    if let Some(Value::Array(picks)) = fields.get_mut(key) {
                        picks.sort_by_cached_key(Value::to_string);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut value = serde_json::to_value(kind).unwrap_or_default();
    strip(&mut value);
    value
}

/// How far apart two numbers may be and still be the same size: a solver's last digits.
const NOISE: f64 = 1e-6;

pub(super) fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= NOISE
}

/// The numbers that differ between two values of one structure, or none when they differ in
/// more than numbers.
pub(super) fn number_changes(a: &Value, b: &Value) -> Option<Vec<(f64, f64)>> {
    fn walk(a: &Value, b: &Value, out: &mut Vec<(f64, f64)>) -> bool {
        match (a, b) {
            (Value::Object(a), Value::Object(b)) => {
                a.len() == b.len() && a.iter().all(|(key, a)| b.get(key).is_some_and(|b| walk(a, b, out)))
            }
            (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| walk(a, b, out)),
            (Value::Number(x), Value::Number(y)) => {
                let (x, y) = (x.as_f64().unwrap_or_default(), y.as_f64().unwrap_or_default());
                if !near(x, y) {
                    out.push((x, y));
                }
                true
            }
            _ => a == b,
        }
    }
    let mut out = Vec::new();
    walk(a, b, &mut out).then_some(out)
}

/// Whether two features are the same to someone who uses the part.
pub(super) fn same(a: &model::Feature, b: &model::Feature) -> bool {
    let kinds = || number_changes(&plain(&a.kind), &plain(&b.kind)).is_some_and(|changes| changes.is_empty());
    (a.body, &a.name, a.suppressed) == (b.body, &b.name, b.suppressed) && kinds()
}
