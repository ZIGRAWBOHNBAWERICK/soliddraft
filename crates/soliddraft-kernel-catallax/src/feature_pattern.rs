//! Saved feature instances expanded by Catallax's editor, with explicit input bindings.

use std::collections::{BTreeMap, BTreeSet};

use catallax_app::{
    pattern::{FeatureInstance, expand_feature},
    soliddraft::Converted,
};
use catallax_numbers::{Decider, Rational};
use catallax_recipe::{Operation, Origin, Recipe, Step, StepId};
use catallax_shapes::{Isometry, RPoint3, RVector3};
use serde_json::{Value, json};
use soliddraft_kernel_api::{KernelError, KernelResult, OpTag, PatternLayout};

pub(super) fn refusal(code: &str) -> KernelError {
    let message = match code {
        "pattern.expansion-exact-parameter" => {
            "This feature pattern rotation cannot be saved exactly. Try quarter or half turns"
        }
        "pattern.expansion" => {
            "The source feature's inputs or references do not match this copy. Select a boss, cut or hole"
        }
        "numbers.operation-budget" | "app.resource-limit" => {
            "Pattern needs too much work to finish. Reduce the number of copies"
        }
        _ => "Pattern could not be built for this feature and layout. Try fewer copies or a simpler source",
    };
    KernelError::InvalidInput(message.into())
}

/// The refusals of a copy, in a mirror's words.
pub(super) fn of_a_mirror(error: KernelError) -> KernelError {
    let refused = match &error {
        KernelError::InvalidInput(message) => message.contains("attern"),
        // The rest would show the engine's own code.
        KernelError::Failed { .. } => true,
        _ => false,
    };
    if !refused {
        return error;
    }
    KernelError::cannot("This feature cannot be mirrored there", "choose another plane, or mirror the whole body")
}

/// What follows the name of a body that goes on as it stands, in the recipe of a pattern that
/// adds copies to it: its own name is there for the step the copies are made of.
pub(super) const STANDING: &str = "_body";

fn id(value: &str) -> KernelResult<StepId> {
    StepId::new(value).map_err(|_| refusal("pattern.expansion"))
}

fn placement(layout: &PatternLayout, [index, row]: [u32; 2], dec: &mut Decider) -> KernelResult<Isometry> {
    let n = Rational::from_i64(i64::from(index));
    Ok(match *layout {
        PatternLayout::Linear { step, .. } => {
            let [x, y, z] = crate::native::vector(step, "pattern step")?.0.map(|v| v.value().clone());
            Isometry::translation(RVector3::new(&x * &n, &y * &n, &z * &n))
        }
        PatternLayout::Grid { step, second_step, .. } => {
            let m = Rational::from_i64(i64::from(row));
            let [x, y, z] = crate::native::vector(step, "pattern step")?.0.map(|v| v.value().clone());
            let [u, v, w] = crate::native::vector(second_step, "pattern step")?.0.map(|v| v.value().clone());
            Isometry::translation(RVector3::new(&x * &n + &u * &m, &y * &n + &v * &m, &z * &n + &w * &m))
        }
        PatternLayout::Circular { axis_origin, axis_direction, angle_deg, .. } => {
            let [x, y, z] = crate::native::point(axis_origin, "pattern axis")?.0.map(|v| v.value().clone());
            let [a, b, c] = crate::native::vector(axis_direction, "pattern axis")?.0.map(|v| v.value().clone());
            let angle = crate::native::degrees(angle_deg, "pattern angle")?.value().clone() * n;
            Isometry::around_axis(&RPoint3::new(x, y, z), &RVector3::new(a, b, c), &angle, dec)
                .map_err(|e| refusal(e.code))?
        }
        PatternLayout::Mirror { plane_origin, plane_normal } => {
            let [x, y, z] = crate::native::point(plane_origin, "mirror plane")?.0.map(|v| v.value().clone());
            let [a, b, c] = crate::native::vector(plane_normal, "mirror plane")?.0.map(|v| v.value().clone());
            Isometry::reflection(&RPoint3::new(x, y, z), &RVector3::new(a, b, c)).map_err(|e| refusal(e.code))?
        }
    })
}

fn union(target: &StepId, tool: &StepId) -> Operation {
    serde_json::from_value(json!({"op":"boolean", "kind":"union", "target":target, "tool":tool}))
        .expect("a generated union is a valid operation")
}

/// The mirror image of one feature.
struct Reflection {
    plane: catallax_recipe::Plane,
    placement: Isometry,
    /// What the name of a copied step starts with.
    prefix: String,
    /// The name of the step that joins the image of the feature that began the part.
    joined: String,
}

impl Reflection {
    /// Adds the image to `recipe`, on its result. What a cut or a boss takes away or adds
    /// is a finished solid, so its image is that solid reflected; a sketch standing on a face
    /// of the part has no reflection of its own. A hole is drilled again at the mirrored
    /// place.
    fn add(
        &self,
        recipe: &mut Recipe,
        graph: &[StepId],
        source: &StepId,
        before: Option<&StepId>,
        dec: &mut Decider,
    ) -> KernelResult<()> {
        let Some(before) = before else {
            let previous = recipe.result.clone();
            let image = self.solid(recipe, source)?;
            let joined = id(&self.joined)?;
            recipe.steps.push(Step { id: joined.clone(), op: union(&previous, &image) });
            recipe.result = joined;
            return Ok(());
        };
        // The steps that changed the body, from the feature's last back to its first.
        let mut changes = Vec::new();
        let mut at = source;
        while at != before {
            let step = recipe.step(at).filter(|step| graph.contains(&step.id));
            let step = step.ok_or_else(|| refusal("mirror.pattern"))?;
            at = match &step.op {
                Operation::Boolean { target, .. } | Operation::Hole { target, .. } => target,
                _ => return Err(refusal("mirror.pattern")),
            };
            changes.push(step.clone());
        }
        for step in changes.into_iter().rev() {
            let previous = recipe.result.clone();
            let copy = id(&format!("{}{}", self.prefix, step.id.as_str()))?;
            match &step.op {
                Operation::Boolean { kind, tool, .. } => {
                    let tool = self.solid(recipe, tool)?;
                    let op = Operation::Boolean { kind: *kind, target: previous, tool };
                    recipe.steps.push(Step { id: copy.clone(), op });
                    recipe.result = copy;
                }
                Operation::Hole { target, .. } => {
                    let others = recipe.steps.iter().filter(|other| other.id != step.id);
                    let others = others.map(|other| (other.id.clone(), other.id.clone())).collect::<BTreeMap<_, _>>();
                    let mut inputs = others.clone();
                    inputs.insert(target.clone(), previous);
                    let instance = FeatureInstance {
                        placement: self.placement.clone(),
                        steps: BTreeMap::from([(step.id.clone(), copy)]),
                        inputs,
                        origins: others,
                    };
                    *recipe = expand_feature(recipe, std::slice::from_ref(&step.id), &step.id, &[instance], dec)
                        .map_err(|e| refusal(e.code))?;
                }
                _ => return Err(refusal("mirror.pattern")),
            }
        }
        Ok(())
    }

    /// Adds the reflection of the finished solid of `tool`.
    fn solid(&self, recipe: &mut Recipe, tool: &StepId) -> KernelResult<StepId> {
        let image = id(&format!("{}{}", self.prefix, tool.as_str()))?;
        let op = Operation::Mirror { body: tool.clone(), plane: self.plane.clone(), keep_original: false };
        recipe.steps.push(Step { id: image.clone(), op });
        Ok(image)
    }
}

/// Replaces one retained placeholder at its original position, ahead of later features.
pub(super) fn expand(converted: &mut Converted, saved: &Value) -> KernelResult<()> {
    let pattern = id(saved["id"].as_str().ok_or_else(|| refusal("pattern.expansion"))?)?;
    let source = id(saved["source"].as_str().ok_or_else(|| refusal("pattern.expansion"))?)?;
    let base = id(saved["base"].as_str().ok_or_else(|| refusal("pattern.expansion"))?)?;
    let standing = base.as_str().ends_with(STANDING);
    let before = saved["before"].as_str().map(id).transpose()?;
    let layout: PatternLayout =
        serde_json::from_value(saved["layout"].clone()).map_err(|_| refusal("pattern.expansion"))?;
    let sizes = match &layout {
        PatternLayout::Linear { count, .. } | PatternLayout::Circular { count, .. } => [*count, 1],
        PatternLayout::Grid { count, second_count, .. } => [*count, *second_count],
        PatternLayout::Mirror { .. } => [2, 1],
    };
    let copies = layout.copies();
    if sizes.iter().any(|n| !(1..=1000).contains(n)) || !(1..=999).contains(&copies.len()) {
        return Err(KernelError::InvalidInput("A feature pattern needs between 2 and 1000 copies".into()));
    }
    let selected = saved["graph"]
        .as_array()
        .ok_or_else(|| refusal("pattern.expansion"))?
        .iter()
        .map(|v| v.as_str().ok_or_else(|| refusal("pattern.expansion")))
        .collect::<KernelResult<BTreeSet<_>>>()?;
    let index =
        converted.recipe.steps.iter().position(|s| s.id == pattern).ok_or_else(|| refusal("pattern.expansion"))?;
    let mut recipe = converted.recipe.clone();
    let final_result = recipe.result.clone();
    let mut suffix = recipe.steps.split_off(index);
    suffix.remove(0);
    recipe.result = base;
    let graph = recipe
        .steps
        .iter()
        .filter(|step| {
            selected.iter().any(|source| {
                let name = step.id.as_str();
                name == *source
                    || name.starts_with(&format!("{source}_path"))
                    || name.starts_with(&format!("{source}_copy"))
                    || name.starts_with(&format!("{source}_join"))
            })
        })
        .map(|step| step.id.clone())
        .collect::<Vec<_>>();
    if graph.is_empty() || !graph.contains(&source) {
        return Err(refusal("pattern.expansion"));
    }
    let members = graph.iter().cloned().collect::<BTreeSet<_>>();
    let external = recipe
        .steps
        .iter()
        .filter(|s| !members.contains(&s.id))
        .map(|s| (s.id.clone(), s.id.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut dec = Decider::default();
    for (copy, cell) in copies {
        if let PatternLayout::Mirror { plane_origin, plane_normal } = layout {
            let reflection = Reflection {
                plane: crate::native::plane(plane_origin, plane_normal, "mirror plane")?,
                placement: placement(&layout, cell, &mut dec)?,
                prefix: format!("{}_copy{copy}_", pattern.as_str()),
                joined: format!("{}_join{copy}", pattern.as_str()),
            };
            let added = recipe.steps.len();
            reflection.add(&mut recipe, &graph, &source, before.as_ref(), &mut dec)?;
            for step in &recipe.steps[added..] {
                converted.steps.insert(step.id.as_str().into(), step.id.clone());
            }
            continue;
        }
        let previous = recipe.result.clone();
        let steps = graph
            .iter()
            .map(|source| Ok((source.clone(), id(&format!("{}_copy{copy}_{}", pattern.as_str(), source.as_str()))?)))
            .collect::<KernelResult<BTreeMap<_, _>>>()?;
        let mut inputs = external.clone();
        if let Some(before) = &before {
            inputs.insert(before.clone(), previous.clone());
        }
        let instance = FeatureInstance {
            placement: placement(&layout, cell, &mut dec)?,
            steps: steps.clone(),
            inputs,
            origins: external.clone(),
        };
        recipe = expand_feature(&recipe, &graph, &source, &[instance], &mut dec).map_err(|e| refusal(e.code))?;
        if before.is_none() {
            let joined = id(&format!("{}_join{copy}", pattern.as_str()))?;
            recipe.steps.push(Step { id: joined.clone(), op: union(&previous, &recipe.result) });
            recipe.result = joined.clone();
            converted.steps.insert(joined.as_str().into(), joined);
        }
        for (_, target) in steps {
            converted.steps.insert(target.as_str().into(), target);
        }
    }
    if standing {
        // The last copy is the result. What only the source was made of is not built again.
        let mut wanted = BTreeSet::from([recipe.result.clone()]);
        for step in recipe.steps.iter().rev() {
            if wanted.contains(&step.id) {
                wanted.extend(step.op.inputs().into_iter().map(|(id, _)| id.clone()));
            }
        }
        recipe.steps.retain(|step| wanted.contains(&step.id));
    } else {
        recipe.steps.push(Step { id: pattern.clone(), op: union(&recipe.result, &recipe.result) });
        recipe.steps.extend(suffix);
        recipe.result = final_result;
    }
    recipe.check().map_err(|_| refusal("pattern.expansion"))?;
    converted.recipe = recipe;
    Ok(())
}

/// Subtract the exact tool's native pattern from the body before the original cut.
pub(super) fn expand_cut_tool(converted: &mut Converted, saved: &Value) -> KernelResult<()> {
    let pattern = id(saved["id"].as_str().ok_or_else(|| refusal("pattern.expansion"))?)?;
    let base = id(saved["base"].as_str().ok_or_else(|| refusal("pattern.expansion"))?)?;
    let tool = id(saved["tool"].as_str().ok_or_else(|| refusal("pattern.expansion"))?)?;
    let layout: PatternLayout =
        serde_json::from_value(saved["layout"].clone()).map_err(|_| refusal("pattern.expansion"))?;
    let tools = id(&format!("{pattern}_tools"))?;
    let index = converted
        .recipe
        .steps
        .iter()
        .position(|step| step.id == pattern)
        .ok_or_else(|| refusal("pattern.expansion"))?;
    converted.recipe.steps[index].op =
        Operation::Boolean { kind: catallax_recipe::BooleanKind::Subtract, target: base, tool: tools.clone() };
    let op = match layout {
        PatternLayout::Mirror { plane_origin, plane_normal } => Operation::Mirror {
            body: tool,
            plane: crate::native::plane(plane_origin, plane_normal, "mirror plane")?,
            keep_original: false,
        },
        _ => Operation::Pattern { body: tool, layout: crate::native::pattern_layout(&layout)? },
    };
    converted.recipe.steps.insert(index, Step { id: tools.clone(), op });
    converted.steps.insert(tools.as_str().into(), tools);
    converted.recipe.check().map_err(|_| refusal("pattern.expansion"))
}

/// The source operation and instance encoded by an expanded step's saved identity.
pub(super) fn instance(step: &str) -> Option<(u32, &str)> {
    let (_, copy) = step.split_once("_copy")?;
    let (index, source) = copy.split_once('_')?;
    Some((index.parse().ok()?, source))
}

/// Use caller tags in the source key so edits never name a transient recipe counter.
pub(super) fn source_key(origin: &Origin, tags: &BTreeMap<String, OpTag>) -> Option<String> {
    fn canonical_step(step: &str, tags: &BTreeMap<String, OpTag>) -> Option<Value> {
        let tag = tags.get(step)?.as_str();
        Some(if let Some((copy, source)) = instance(step) {
            json!({"step":tag, "copy":copy, "of":canonical_step(source, tags)?})
        } else {
            json!(tag)
        })
    }
    fn canonical(value: &mut Value, tags: &BTreeMap<String, OpTag>) -> Option<()> {
        match value {
            Value::Object(fields) => {
                for (key, value) in fields {
                    if key == "step" {
                        let step = value.as_str()?;
                        *value = canonical_step(step, tags)?;
                    } else {
                        canonical(value, tags)?;
                    }
                }
            }
            Value::Array(values) => {
                for value in values {
                    canonical(value, tags)?;
                }
            }
            _ => (),
        }
        Some(())
    }
    let mut role = serde_json::to_value(&origin.role).ok()?;
    canonical(&mut role, tags)?;
    let source = if let Some((copy, step)) = instance(origin.step.as_str()) {
        let source = Origin { step: StepId::new(step).ok()?, role: origin.role.clone() };
        json!({"step":tags.get(origin.step.as_str())?.as_str(), "copy":copy, "of":source_key(&source, tags)?})
    } else {
        json!({"step":tags.get(origin.step.as_str())?.as_str(), "role":role})
    };
    Some(source.to_string())
}
