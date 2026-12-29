//! Replies to tools stay short. What is recorded about reading a file grows with the file: a
//! row for each repaired face, a name for each item, joint and note. A reply gives how
//! many there are and the worst of them, and the whole record when it is asked for.

use serde_json::{Value, json};
use soliddraft_kernel_api::RepairRecord;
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

/// The record of an import: its repaired faces counted, the furthest moved first, and the limits
/// reading the file was held to.
pub(crate) fn record(record: &RepairRecord) -> Value {
    let mut shown = record.clone();
    // What reading a file recorded runs to megabytes for an assembly.
    if let Some(recorded) = &record.tolerant {
        shown.tolerant = Some(json!({ "controls": recorded["controls"] }).into());
    }
    let mut value = json!(shown);
    worst(&mut value, "face_tolerances", |face| mm(face, "deviation_upper_mm"));
    shorten(&mut value);
    value
}

/// What reading a file's manufacturing information did.
pub(crate) fn pmi_report(report: &PmiImport) -> Value {
    let mut value = json!(report);
    shorten(&mut value);
    value
}

/// A review of a file: what replacing another with it leaves needing repair, cut to a reply's length.
pub(crate) fn review(mut review: Value) -> Value {
    shorten(&mut review);
    review
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_counts_the_faces_and_gives_the_worst() {
        let face = |n: usize| {
            json!({ "solid": "#1", "face": format!("#{n}"), "deviation_lower_mm": "0",
                "deviation_upper_mm": format!("0.{n:04}"), "approved_tolerance_mm": "1",
                "feature_size_squared_mm2": "1" })
        };
        let source = json!({ "name": "a.igs", "sha256": "" });
        let read =
            json!({ "format": "r/2", "source": source, "face_tolerances": (0..900).map(face).collect::<Vec<_>>() });
        let shown = record(&serde_json::from_value(read).unwrap());
        let faces = shown["face_tolerances"].as_array().unwrap();
        let ids: Vec<&str> = faces.iter().filter_map(|face| face["face"].as_str()).collect();
        assert_eq!(ids, ["#899", "#898", "#897", "#896", "#895"]);
        assert_eq!(shown["face_tolerances_total"], 900);
        assert!(shown.to_string().len() < 4000, "{shown}");
    }
}
