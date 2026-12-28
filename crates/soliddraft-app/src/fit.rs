//! How closely the faces of a part that is not exact meet, in the words its properties and the
//! assistant's answers show it in. It is found when the part opens or a step is built.

use serde_json::{Value, json};
use soliddraft_kernel_api::{BodyAccuracy, BodyFit, BodyId, FaceId, GapCause};

use crate::document::Document;

/// A distance under this, in millimetres, is none.
const NONE: f64 = 1e-9;

/// A distance rounded up to two digits, written out in full.
fn distance(mm: f64) -> f64 {
    if mm < NONE {
        return 0.0;
    }
    let digits = (1 - mm.log10().floor() as i32).max(0);
    let scale = 10f64.powi(digits);
    // A hair over a digit is that digit's own rounding.
    (mm * scale - 1e-4).ceil() / scale
}

fn millimetres(mm: f64) -> String {
    format!("{} mm", distance(mm))
}

/// What is known of the faces of a body that is not exact, and `None` for one that is.
fn found(doc: &Document, body: BodyId) -> Option<Option<BodyFit>> {
    let kernel = doc.kernel();
    let exact = matches!(kernel.body_accuracy(body), Ok(BodyAccuracy::Exact) | Err(_));
    (!exact).then(|| kernel.body_fit(body).ok().flatten())
}

/// The rows a body's properties have for it: the largest gap, and where and why it is larger than
/// the file the body came from says. An exact body has none.
pub(crate) fn rows(doc: &Document, body: BodyId) -> Vec<(String, String)> {
    let Some(fit) = found(doc, body) else { return Vec::new() };
    let mut rows = vec![("Largest gap".to_owned(), gap(fit.as_ref()))];
    if let Some(fit) = fit.filter(BodyFit::above_file)
        && let Some(file) = fit.file_mm
    {
        rows.push((
            "File states".to_owned(),
            format!("{} mm, which is less. {}", (file * 1e12).round() / 1e12, cause(doc, &fit)),
        ));
    }
    rows
}

/// The same in a line, for the part as a whole: of its loosest body. `None` when all are exact.
pub(crate) fn line(doc: &Document) -> Option<String> {
    let bodies = doc.model().live_bodies();
    let loose = bodies.into_iter().filter_map(|(_, body)| Some((body, found(doc, body)?)));
    let widest = |fit: &Option<BodyFit>| fit.as_ref().and_then(|fit| fit.gap_mm).unwrap_or(-1.0);
    let (body, _) = loose.max_by(|a, b| widest(&a.1).total_cmp(&widest(&b.1)))?;
    let said: Vec<String> = rows(doc, body).into_iter().map(|(label, text)| format!("{label}: {text}.")).collect();
    Some(format!("Close, not exact. {}", said.join(" ")))
}

/// The same for the assistant.
pub(crate) fn json(doc: &Document, body: BodyId) -> Option<Value> {
    let fit = found(doc, body)?;
    let words: Vec<String> = rows(doc, body).into_iter().map(|(label, text)| format!("{label}: {text}.")).collect();
    let mut said = json!({ "exact": false, "largest_gap_mm": null, "words": words.join(" ") });
    let Some(fit) = fit else { return Some(said) };
    said["largest_gap_mm"] = json!(fit.gap_mm.map(distance));
    said["file_states_mm"] = json!(fit.file_mm);
    if fit.above_file() {
        said["larger_than_file_states"] = true.into();
        said["edge"] = json!(fit.edge.and_then(|edge| crate::command_tools::name_of_edge(doc, edge)));
        said["at"] = json!(fit.at.map(|at| [at.x, at.y, at.z].map(|along| (along * 1e3).round() / 1e3)));
    }
    Some(said)
}

fn gap(fit: Option<&BodyFit>) -> String {
    let Some(fit) = fit else { return "Not measured. Precision measures it".into() };
    let Some(mm) = fit.gap_mm else { return "It could not be measured".into() };
    let said = match fit.cause {
        Some(GapCause::Closed) => format!("About {} in the file, closed when it was opened", millimetres(mm)),
        _ if mm < NONE => "None found between its faces".into(),
        _ => format!("About {} between its faces", millimetres(mm)),
    };
    match fit.unmeasured {
        0 => said,
        1 => format!("{said}. One edge could not be measured"),
        n => format!("{said}. {n} edges could not be measured"),
    }
}

/// Where the largest gap is, and why there is one.
fn cause(doc: &Document, fit: &BodyFit) -> String {
    let name = |face: &FaceId| {
        let named = doc.named_face(*face)?;
        let feature = doc.feature(named.feature)?;
        Some(format!("{} · {}", feature.name, named.label))
    };
    let mut names: Vec<String> = fit.faces.iter().filter_map(name).collect();
    names.dedup();
    let edge = match names.as_slice() {
        [a, b, ..] => format!("the edge between {a} and {b}"),
        [a] => format!("an edge of {a}"),
        [] => "one of its edges".into(),
    };
    match fit.cause {
        Some(GapCause::Face(face)) => {
            let off = name(&face).unwrap_or_else(|| "one of its faces".into());
            format!("The gap is at {edge}: that edge does not lie on {off}")
        }
        Some(GapCause::Corner) => {
            format!("The gap is at the end of {edge}: the corner there is not where its faces meet")
        }
        Some(GapCause::Closed) => "The file leaves its faces that far apart".into(),
        Some(GapCause::Edge) | None => format!("The gap is at {edge}: that edge does not lie on its faces"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_distance_is_rounded_up_and_never_written_with_an_exponent() {
        let said = [0.0, 1e-10, 1e-7, 3.21e-6, 0.003, 0.0999999, 0.1, 1.21, 12.3].map(millimetres);
        let expected =
            ["0 mm", "0 mm", "0.0000001 mm", "0.0000033 mm", "0.003 mm", "0.1 mm", "0.1 mm", "1.3 mm", "13 mm"];
        assert_eq!(said, expected);
    }
}
