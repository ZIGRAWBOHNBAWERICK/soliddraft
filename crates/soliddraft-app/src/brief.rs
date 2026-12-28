//! Replies to tools stay short. What is recorded about reading a file grows with the file: a
//! row for each repair and each face, a name for each item, joint and note. A reply gives how
//! many there are and the worst of them, and the whole record when it is asked for.

use serde_json::{Value, json};
use soliddraft_kernel_api::{Approval, RepairRecord};
use soliddraft_model::pmi::PmiImport;

/// The most entries a reply lists of anything recorded about a file.
pub(crate) const LISTED: usize = 20;
/// The most measured rows a reply gives, the worst first.
const WORST: usize = 5;

/// Cuts every list in `value` that is longer than a reply lists to its first entries, and
/// says beside it how many there were, as `<name>_total`.
pub(crate) fn shorten(value: &mut Value) {
    match value {
        Value::Array(entries) => entries.iter_mut().for_each(shorten),
        Value::Object(fields) => {
            let mut totals = Vec::new();
            for (name, field) in fields.iter_mut() {
                if let Value::Array(entries) = field
                    && entries.len() > LISTED
                {
                    totals.push((format!("{name}_total"), entries.len().into()));
                    entries.truncate(LISTED);
                }
                shorten(field);
            }
            fields.extend(totals);
        }
        _ => {}
    }
}

/// Keeps the worst rows of `holder[name]`, the highest `rank` first, and says how many
/// there were. A list no longer than that stays as it is.
fn worst(holder: &mut Value, name: &str, rank: impl Fn(&Value) -> f64) {
    let Some(rows) = holder.get_mut(name).and_then(Value::as_array_mut) else { return };
    let total = rows.len();
    if total <= WORST {
        return;
    }
    rows.sort_by(|a, b| rank(b).total_cmp(&rank(a)));
    rows.truncate(WORST);
    holder[format!("{name}_total")] = total.into();
}

/// A distance a record writes as a decimal string, mm.
fn mm(row: &Value, name: &str) -> f64 {
    row[name].as_str().and_then(|text| text.parse().ok()).unwrap_or_default()
}

/// The record of an import: its repairs and faces counted, the furthest moved first, and of a
/// tolerant read the limits it was held to.
pub(crate) fn record(record: &RepairRecord) -> Value {
    let mut shown = record.clone();
    // What a tolerant read recorded runs to megabytes for an assembly.
    if let Some(recorded) = &record.tolerant {
        shown.tolerant = Some(json!({ "controls": recorded["controls"] }).into());
    }
    let mut value = json!(shown);
    if record.changes.len() > WORST {
        let approved = |how| record.changes.iter().filter(|change| change.approval == how).count();
        value["changes_by_approval"] = json!({
            "automatic": approved(Approval::Automatic),
            "user": approved(Approval::User),
            "declined": approved(Approval::Declined),
        });
    }
    // A declined repair leaves its gap open, which is worse than any movement.
    worst(&mut value, "changes", |change| {
        if change["approval"] == "declined" { f64::INFINITY } else { mm(change, "max_movement_mm") }
    });
    worst(&mut value, "face_tolerances", |face| mm(face, "deviation_upper_mm"));
    worst(&mut value, "source_incidence", |face| mm(face, "source_to_result_upper_mm"));
    shorten(&mut value);
    value
}

/// What reading a file's manufacturing information did.
pub(crate) fn pmi_report(report: &PmiImport) -> Value {
    let mut value = json!(report);
    shorten(&mut value);
    value
}

/// A review of a file's repairs. Every question stays, since each takes an answer; of the
/// repairs that take none, the widest gaps.
pub(crate) fn review(mut review: Value) -> Value {
    if let Some(proposals) = review.get_mut("proposals").and_then(Value::as_array_mut) {
        let total = proposals.len();
        let (asked, automatic): (Vec<_>, Vec<_>) =
            std::mem::take(proposals).into_iter().partition(|proposal| proposal["disposition"] == "ask");
        let mut repairs = json!({ "automatic": automatic });
        worst(&mut repairs, "automatic", |proposal| mm(proposal, "distance_max_mm"));
        proposals.extend(asked);
        proposals.extend(repairs["automatic"].take().as_array().into_iter().flatten().cloned());
        if proposals.len() < total {
            review["proposals_total"] = total.into();
        }
    }
    if let Some(lost) = review.get_mut("needs_repair") {
        let mut held = json!({ "needs_repair": lost.take() });
        shorten(&mut held);
        for (name, field) in held.as_object().into_iter().flatten() {
            review[name] = field.clone();
        }
    }
    review
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_counts_the_repairs_and_gives_the_worst() {
        let change = |n: usize, approval: &str| {
            let bounds = [["0", "0", "0"], ["1", "1", "1"]];
            json!({
                "id": format!("g{n}"), "entities": (0..30).map(|e| format!("#{e}")).collect::<Vec<_>>(),
                "kind": "body_gap", "bounds_before": bounds, "bounds_after": bounds,
                "max_movement_mm": format!("0.{n:04}"), "tolerance_mm": "1", "reason": "", "approval": approval,
            })
        };
        let mut changes: Vec<Value> = (0..900).map(|n| change(n, "automatic")).collect();
        changes[7] = change(7, "declined");
        let source = json!({ "name": "a.step", "sha256": "" });
        let read = json!({ "format": "r/2", "source": source, "changes": changes });
        let shown = record(&serde_json::from_value(read).unwrap());
        let ids: Vec<&str> = shown["changes"].as_array().unwrap().iter().filter_map(|c| c["id"].as_str()).collect();
        assert_eq!(ids, ["g7", "g899", "g898", "g897", "g896"]);
        assert_eq!(shown["changes_total"], 900);
        assert_eq!(shown["changes_by_approval"], json!({ "automatic": 899, "user": 0, "declined": 1 }));
        assert_eq!(
            (shown["changes"][0]["entities"].as_array().unwrap().len(), &shown["changes"][0]["entities_total"]),
            (LISTED, &json!(30))
        );
        assert!(shown.to_string().len() < 4000, "{shown}");
    }

    #[test]
    fn a_review_keeps_every_question() {
        let proposal = |n: usize, disposition: &str| json!({ "id": format!("g{n}"), "disposition": disposition, "distance_max_mm": format!("0.{n:04}") });
        let proposals: Vec<Value> = (0..100).map(|n| proposal(n, if n % 10 == 0 { "ask" } else { "auto" })).collect();
        let shown = review(json!({ "proposals": proposals }));
        let rows = shown["proposals"].as_array().unwrap();
        assert_eq!(rows.iter().filter(|p| p["disposition"] == "ask").count(), 10);
        assert_eq!((rows.len(), &shown["proposals_total"], &rows[10]["id"]), (15, &json!(100), &json!("g99")));
    }
}
