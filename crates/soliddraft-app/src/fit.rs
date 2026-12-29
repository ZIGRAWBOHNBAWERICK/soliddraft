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

fn said(doc: &Document, body: BodyId) -> String {
    let said: Vec<String> = rows(doc, body).into_iter().map(|(label, text)| format!("{label}: {text}.")).collect();
    said.join(" ")
}

/// The same in a line, for the part as a whole: its widest gap, and the widest that is more than
/// its own file says, which may be of another body. `None` when all are exact.
pub(crate) fn line(doc: &Document) -> Option<String> {
    let bodies = doc.model().live_bodies();
    let loose: Vec<_> = bodies.into_iter().filter_map(|(key, body)| Some(((key, body), found(doc, body)?))).collect();
    let fits: Vec<_> = loose.iter().map(|(_, fit)| fit.as_ref()).collect();
    let Telling { widest, above, more, open } = telling(&fits)?;
    let mut line = format!("Close, not exact. {}", said(doc, loose[widest].0.1));
    if let Some(above) = above {
        let (key, body) = loose[above].0;
        line += &format!(" {}: {}", doc.body_name(key), said(doc, body));
    }
    let bodies = |count: usize| match count {
        1 => "One other body".to_owned(),
        n => format!("{n} other bodies"),
    };
    if more > 0 {
        line += &format!(
            " {} also {} a gap larger than the file states.",
            bodies(more),
            if more == 1 { "has" } else { "have" }
        );
    }
    if open > 0 {
        line += &format!(" {} could not be measured everywhere.", bodies(open));
    }
    Some(line)
}

/// Which bodies a line about them all has to name, by their places, and how many it only counts.
#[derive(Debug, PartialEq)]
struct Telling {
    /// The one with the widest gap.
    widest: usize,
    /// The one with the widest gap over what its own file states, where that is another.
    above: Option<usize>,
    /// The others with a gap over what their files state.
    more: usize,
    /// The others with an edge that was not measured.
    open: usize,
}

fn telling(fits: &[Option<&BodyFit>]) -> Option<Telling> {
    let gap = |place: &usize| fits[*place].and_then(|fit| fit.gap_mm).unwrap_or(-1.0);
    let widest_of = |places: &mut dyn Iterator<Item = usize>| places.max_by(|a, b| gap(a).total_cmp(&gap(b)));
    let widest = widest_of(&mut (0..fits.len()))?;
    let is_above = |place: &usize| fits[*place].is_some_and(BodyFit::above_file);
    let above = if is_above(&widest) { None } else { widest_of(&mut (0..fits.len()).filter(is_above)) };
    let others = || (0..fits.len()).filter(|place| *place != widest && Some(*place) != above);
    let is_open = |place: &usize| fits[*place].is_none_or(|fit| fit.gap_mm.is_none() || fit.unmeasured > 0);
    Some(Telling { widest, above, more: others().filter(is_above).count(), open: others().filter(is_open).count() })
}

/// The same for the assistant.
pub(crate) fn json(doc: &Document, body: BodyId) -> Option<Value> {
    let fit = found(doc, body)?;
    let mut said = json!({ "exact": false, "largest_gap_mm": null, "words": said(doc, body) });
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

    #[test]
    fn a_wide_gap_that_a_file_allows_does_not_hide_a_narrow_one_over_what_another_states() {
        let fit = |gap_mm, file_mm, unmeasured| BodyFit {
            gap_mm,
            edge: None,
            faces: Vec::new(),
            cause: None,
            at: None,
            unmeasured,
            file_mm,
        };
        let allowed = fit(Some(0.003), Some(0.01), 0);
        let over = fit(Some(0.002), Some(1e-6), 0);
        let less_over = fit(Some(0.001), Some(1e-6), 2);
        let tell = |fits: &[Option<&BodyFit>]| {
            let told = telling(fits).unwrap();
            (told.widest, told.above, told.more, told.open)
        };
        assert_eq!(tell(&[Some(&allowed), Some(&over)]), (0, Some(1), 0, 0));
        assert_eq!(tell(&[Some(&less_over), Some(&over), Some(&allowed), None]), (2, Some(1), 1, 2));
        assert_eq!(tell(&[Some(&over), Some(&less_over)]), (0, None, 1, 1));
        assert_eq!(tell(&[None]), (0, None, 0, 0));
        assert_eq!(telling(&[]), None);
    }

    /// The second file says it is closer than it is, and the first is wider and says so.
    #[test]
    fn a_second_body_says_what_the_first_does_not() {
        use crate::command_tools::{CommandTools, ProposalBook, Surface};
        use soliddraft_assistant::{Caller, tools::call_checked};

        const BLOCK: &str = include_str!("../tests/data/bored-block.step");
        let mut doc = Document::new("two", crate::startup::kernel());
        let import = |doc: &mut Document, name: &str, source: &str| {
            let path = std::env::temp_dir().join(format!("soliddraft-fit-{name}-{}.step", std::process::id()));
            std::fs::write(&path, source).unwrap();
            let mut book = ProposalBook::default();
            let mut call = |name: &str, input: Value| -> Value {
                let mut tools = CommandTools { doc: &mut *doc, book: &mut book, surface: Surface::Mcp, drawing: None };
                let out = call_checked(&mut tools, name, input, &Caller::Mcp { client: "test".into() });
                assert!(!out.is_error, "{name}: {}", out.content);
                serde_json::from_str(&out.content).unwrap_or(Value::Null)
            };
            let token = call("preview_import", json!({ "path": path, "format": "step" }))["token"].clone();
            call("import_step", json!({ "path": path, "preview_token": token, "decline": [] }));
            std::fs::remove_file(path).unwrap();
        };
        import(&mut doc, "allowed", &BLOCK.replacen("LENGTH_MEASURE(1.E-6)", "LENGTH_MEASURE(0.01)", 1));
        let first = "Close, not exact. Largest gap: About 0.003 mm in the file, closed when it was opened.";
        assert_eq!(line(&doc).unwrap(), first);

        let mut beside = String::new();
        for statement in BLOCK.replacen("6.003", "6.002", 1).split_inclusive('\n') {
            let parts = statement.split_once("CARTESIAN_POINT('',(").filter(|_| !statement.starts_with("#195="));
            match parts.and_then(|(number, at)| Some((number, at.split_once(',')?))) {
                Some((number, (x, rest))) => {
                    let x: f64 = x.parse().unwrap();
                    beside += &format!("{number}CARTESIAN_POINT('',({:?},{rest}", x + 40.0);
                }
                None => beside += statement,
            }
        }
        doc.new_body();
        import(&mut doc, "beside", &beside);
        assert_eq!(doc.model().live_bodies().len(), 2);
        let both = line(&doc).unwrap();
        let (own, other) = both.split_at(first.len());
        assert_eq!(own, first);
        let said = ": Largest gap: About 0.002 mm in the file, closed when it was opened. \
                    File states: 0.000001 mm, which is less. ";
        assert!(other.contains(said), "{both}");
    }
}
