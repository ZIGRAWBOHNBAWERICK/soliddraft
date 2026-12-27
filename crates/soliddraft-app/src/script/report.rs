//! What a run tells its caller about the part it left.

use serde_json::{Value, json};
use soliddraft_kernel_api::{Amount, BodyAccuracy, BodyId, CONTACT_MM, PlacedBody};

use crate::document::Document;

fn hundredths(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// The part's volume, mass and clashes between its bodies.
pub(super) fn measured(doc: &Document) -> Value {
    let bodies: Vec<(u32, BodyId, String)> =
        doc.model().live_bodies().into_iter().map(|(key, body)| (key, body, doc.body_name(key))).collect();
    let mut rows = Vec::new();
    // Which bodies have numbers that are estimates.
    let mut doubtful = Vec::new();
    let (mut volume, mut mass) = (Some(Amount::default()), Some(Amount::default()));
    let mut known = Amount::default();
    for (key, body, name) in &bodies {
        let properties = doc.kernel().mass_properties(*body).ok();
        let material = doc.body_material(*key);
        // An approximate body's numbers are estimates, also when it cannot be measured.
        let approximate = doc.kernel().body_accuracy(*body).is_ok_and(|a| a != BodyAccuracy::Exact);
        let own = properties.as_ref().map(|p| p.volume.doubted(approximate));
        let weight = properties
            .as_ref()
            .and_then(|p| soliddraft_materials::mass::of_body(p, material).ok())
            .map(|mass| mass.kg * 1000.0);
        volume = volume.zip(own).map(|(all, one)| all + one);
        mass = mass.zip(weight).map(|(all, one)| all + one);
        known = own.map_or(known, |own| known + own);
        doubtful.push(approximate || own.is_some_and(|own| own.estimate().is_some()));
        let mut row = json!({
            "name": name,
            "volume_mm3": null,
            "mass_g": null,
            "material": material.map(|m| m.name.clone()),
        });
        for (key, amount) in [("volume_mm3", own), ("mass_g", weight)] {
            if let Some(amount) = amount {
                amount.rounded(hundredths).write(&mut row, key);
            }
        }
        rows.push(row);
    }
    let (clashes, not_compared) = clashes(doc, &bodies, &doubtful);
    let mut report = json!({
        "volume_mm3": null,
        "mass_g": null,
        "bodies": rows,
        "clashes": clashes,
        "not_compared": not_compared,
    });
    if !bodies.is_empty() {
        for (key, amount) in [("volume_mm3", volume), ("mass_g", mass)] {
            if let Some(amount) = amount {
                amount.rounded(hundredths).write(&mut report, key);
            }
        }
    }
    // A total that could not be made still warns of the estimates among its bodies.
    if let Some(estimate) = known.estimate() {
        report["estimate"] = estimate.words().into();
    }
    report
}

/// What follows the report's volume and mass when they are estimates.
pub(crate) fn estimated(report: &Value) -> String {
    report["estimate"].as_str().map(|words| format!(" ({words})")).unwrap_or_default()
}

/// The pairs of bodies that share space, and the pairs that could not be compared.
fn clashes(doc: &Document, bodies: &[(u32, BodyId, String)], doubtful: &[bool]) -> (Vec<Value>, Vec<Value>) {
    let kernel = doc.kernel();
    let boxes: Vec<_> = bodies.iter().map(|(_, body, _)| kernel.topology(*body).ok().map(|t| t.bbox)).collect();
    let still = |body: BodyId| PlacedBody { body, translation: [0.0; 3], rotation: [0.0, 0.0, 0.0, 1.0] };
    let (mut found, mut unknown) = (Vec::new(), Vec::new());
    for (i, (_, a, first)) in bodies.iter().enumerate() {
        for (j, (_, b, second)) in bodies.iter().enumerate().skip(i + 1) {
            if let (Some(p), Some(q)) = (&boxes[i], &boxes[j])
                && [
                    (p.min.x, p.max.x, q.min.x, q.max.x),
                    (p.min.y, p.max.y, q.min.y, q.max.y),
                    (p.min.z, p.max.z, q.min.z, q.max.z),
                ]
                .iter()
                .any(|(low, high, other_low, other_high)| high < other_low || other_high < low)
            {
                continue;
            }
            match kernel.body_relation(still(*a), still(*b), None, CONTACT_MM).map(|relation| relation.overlap) {
                Ok(Ok(overlap)) if overlap.positive == Some(false) => {}
                Ok(Ok(overlap)) if overlap.positive == Some(true) => {
                    let mut clash = json!({ "bodies": [first, second] });
                    let shared = Amount::from(overlap.volume.value).doubted(doubtful[i] || doubtful[j]);
                    shared.rounded(hundredths).write(&mut clash, "volume_mm3");
                    found.push(clash);
                }
                _ => unknown.push(json!([first, second])),
            }
        }
    }
    (found, unknown)
}

/// The whole report: what changed in the tree, the measurements and what was printed.
pub(super) fn report(before: &Document, after: &Document, printed: &[String]) -> Value {
    let was = |id| before.feature(id);
    let names = |keep: &dyn Fn(&crate::document::Feature) -> bool| -> Vec<String> {
        after.features.iter().filter(|f| keep(f)).map(|f| f.name.clone()).collect()
    };
    let mut report = measured(after);
    report["added"] = json!(names(&|f| was(f.id).is_none()));
    report["changed"] = json!(names(
        &|f| was(f.id).is_some_and(|b| b.kind != f.kind || b.name != f.name || b.suppressed != f.suppressed)
    ));
    report["removed"] =
        before.features.iter().filter(|f| after.feature(f.id).is_none()).map(|f| Value::from(f.name.clone())).collect();
    report["printed"] = json!(printed);
    report
}

/// The report in one line, for the note under the viewport.
pub(super) fn sentence(report: &Value) -> String {
    let count = |key: &str| report[key].as_array().map_or(0, Vec::len);
    let mut parts = Vec::new();
    if let Some(volume) = report["volume_mm3"].as_f64() {
        parts.push(format!("{volume} mm³"));
    }
    if let Some(mass) = report["mass_g"].as_f64() {
        parts.push(format!("{mass:.1} g"));
    }
    let mut text = if parts.is_empty() { "ran".to_owned() } else { parts.join(", ") + &estimated(report) };
    for clash in report["clashes"].as_array().into_iter().flatten() {
        let name = |i: usize| clash["bodies"][i].as_str().unwrap_or_default();
        text += &format!(". {} and {} clash over {} mm³{}", name(0), name(1), clash["volume_mm3"], estimated(clash));
    }
    if count("not_compared") > 0 {
        text += &format!(". {} pairs of bodies could not be compared", count("not_compared"));
    }
    if let Some(last) = report["printed"].as_array().and_then(|lines| lines.last()).and_then(Value::as_str) {
        text += &format!(". {last}");
    }
    text
}
