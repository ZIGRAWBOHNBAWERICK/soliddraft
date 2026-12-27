//! What Precision says: the answer in one sentence, then the numbers.

use super::measure::{BodyReport, PartReport, Size};

/// A distance below this is not worth a number, nor a mark on the model, in millimetres.
pub(crate) const LEAST: f64 = 1e-4;

/// A distance rounded up to two digits, or a plain statement when it is too small to matter.
pub(crate) fn length(mm: f64) -> String {
    if mm < LEAST {
        return format!("less than {LEAST} mm");
    }
    let digits = (1 - mm.log10().floor() as i32).max(0);
    let scale = 10f64.powi(digits);
    // A hair under the next digit is that digit's own rounding.
    let up = (mm * scale - 1e-9).ceil() / scale;
    let said = format!("{up:.*}", digits as usize);
    let said = if digits > 0 { said.trim_end_matches('0').trim_end_matches('.') } else { &said };
    format!("{said} mm")
}

/// "about" before a measured distance, which one too small to state does not need.
fn about(mm: f64) -> String {
    let said = length(mm);
    if said.starts_with("less") { said } else { format!("about {said}") }
}

/// How precise a part is, by the one rule that the sentence of a part, that of an assembly and the
/// mark on the model follow.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grade {
    Exact,
    /// Off by less than is worth a number.
    AsGood,
    /// Its faces meet to within this, in millimetres.
    Loose(f64),
    /// It has faces fitted to within this, and is off nowhere by more.
    Fitted(f64),
    /// It is not exact, and by how much was not found.
    Unmeasured,
    Field,
}

fn grade(report: &PartReport) -> Grade {
    if report.bodies.iter().any(|b| b.field) {
        return Grade::Field;
    }
    let (gap, fitted) = (report.most_off(false), report.most_off(true));
    match (gap.filter(|mm| *mm >= LEAST), fitted.filter(|mm| *mm >= LEAST)) {
        (Some(gap), Some(fitted)) if fitted > gap => Grade::Fitted(fitted),
        (Some(gap), _) => Grade::Loose(gap),
        (None, Some(fitted)) => Grade::Fitted(fitted),
        (None, None) if !report.measured_whole() => Grade::Unmeasured,
        (None, None) if gap.is_none() && fitted.is_none() => Grade::Exact,
        (None, None) => Grade::AsGood,
    }
}

/// Whether some of its bodies are surfaces, which are no less exact for it.
fn surfaces(report: &PartReport) -> bool {
    report.bodies.iter().any(|b| !b.solid && !b.field)
}

/// How precise one part is, in a sentence about `it`: "This part" or its name.
pub(crate) fn part(report: &PartReport, it: &str) -> String {
    let grade = grade(report);
    if grade == Grade::Field {
        return format!("{it} is a lattice or a field: how close it comes is set when you export it.");
    }
    let shape = if surfaces(report) { " It is surfaces, not a solid." } else { "" };
    let fitted = report.most_off(true).filter(|mm| *mm >= LEAST);
    if report.bodies.iter().all(|b| b.exact) {
        return match fitted {
            None => format!("{it} is exact.{shape}"),
            Some(mm) => format!("{it} is exact, except for faces fitted to within {}.{shape}", length(mm)),
        };
    }
    let fitted = fitted.map(|mm| format!(" It has faces fitted to within {}.", length(mm))).unwrap_or_default();
    let Some(gap) = report.most_off(false) else {
        return format!("{it} is not exact, and how well its faces meet could not be measured.{fitted}{shape}");
    };
    if grade == Grade::AsGood {
        return format!("{it} is as good as exact: its faces meet to within {}.{shape}", length(gap));
    }
    let sure = report.at_most_mm().map(|most| format!(", and never worse than {}", length(most.max(gap))));
    let rest = match report.unmeasured() {
        0 => String::new(),
        1 => " One edge could not be measured.".into(),
        n => format!(" {n} edges could not be measured."),
    };
    let sure = sure.unwrap_or_default();
    format!("{it} is not exact: its faces meet to within {}{sure}.{rest}{fitted}{shape}", about(gap))
}

fn count(n: usize) -> String {
    if n == 1 { "1 part".to_owned() } else { format!("{n} parts") }
}

/// How precise an assembly is: how many of all its parts are exact, the least precise of them,
/// and what else there is to know of the others, each counted apart.
pub(crate) fn assembly(parts: &[(&str, &Result<PartReport, String>)]) -> String {
    let all = parts.len();
    let read: Vec<(&str, &PartReport)> = parts.iter().filter_map(|(name, r)| Some((*name, r.as_ref().ok()?))).collect();
    let failed = all - read.len();
    if read.is_empty() {
        return "No part of this assembly could be measured.".into();
    }
    if let ([(name, report)], 1) = (read.as_slice(), all) {
        return part(report, name);
    }
    let grades: Vec<Grade> = read.iter().map(|(_, r)| grade(r)).collect();
    let of = |wanted: &dyn Fn(&Grade) -> bool| grades.iter().filter(|g| wanted(g)).count();
    let exact = of(&|g| *g == Grade::Exact);
    let good = exact + of(&|g| *g == Grade::AsGood);
    let mut said = vec![match exact {
        n if n == all => format!("All {all} parts are exact."),
        _ if good == all => {
            format!("All {all} parts are as good as exact: their faces meet to within {}.", length(0.0))
        }
        0 if failed == 0 => format!("None of the {all} parts is exact."),
        0 => "No part was found to be exact.".into(),
        1 => format!("1 of {all} parts is exact."),
        n => format!("{n} of {all} parts are exact."),
    }];
    let off = |g: &Grade| match g {
        Grade::Loose(mm) | Grade::Fitted(mm) => *mm,
        _ => 0.0,
    };
    let least = read.iter().zip(&grades).max_by(|a, b| off(a.1).total_cmp(&off(b.1)));
    match least {
        Some(((name, _), Grade::Loose(mm))) => {
            said.push(format!("The least precise is {name}: its faces meet to within {}.", about(*mm)));
        }
        Some(((name, _), Grade::Fitted(mm))) => {
            said.push(format!("The least precise is {name}: it has faces fitted to within {}.", length(*mm)));
        }
        _ => {}
    }
    match read.iter().filter(|(_, r)| !r.measured_whole()).count() {
        0 => {}
        n => said.push(format!("How well the faces meet could not be measured everywhere in {}.", count(n))),
    }
    match of(&|g| *g == Grade::Field) {
        0 => {}
        1 => said.push("1 part is a lattice or a field: how close it comes is set when you export it.".into()),
        n => said.push(format!("{n} parts are lattices or fields: how close they come is set when you export them.")),
    }
    let sheets: Vec<&str> = read.iter().filter(|(_, r)| surfaces(r)).map(|(name, _)| *name).collect();
    match sheets.as_slice() {
        [] => {}
        [one] => said.push(format!("{one} is surfaces, not a solid.")),
        several => said.push(format!("{} parts are surfaces, not solids.", several.len())),
    }
    if failed > 0 {
        said.push(format!("{} could not be measured.", count(failed)));
    }
    said.join(" ")
}

/// What a volume and an area leave out.
pub(crate) fn without(parts: usize) -> Option<String> {
    (parts > 0).then(|| format!("This leaves out {}, whose size is not known.", count(parts)))
}

/// A volume and an area, each with how sure it is.
pub(crate) fn size(size: &Size) -> [String; 2] {
    let sure = match size.estimate {
        None => " from the exact shape".to_owned(),
        Some(estimate) => match estimate.volume_error {
            Some(_) => format!(" ({})", estimate.words()),
            None => " (estimate)".into(),
        },
    };
    let area = if size.estimate.is_some() { " (estimate)" } else { " from the exact shape" };
    [format!("Volume {} mm³{sure}", number(size.volume)), format!("Area {} mm²{area}", number(size.area))]
}

fn number(v: f64) -> String {
    let digits = if v.abs() >= 1000.0 { 1 } else { 3 };
    format!("{v:.digits$}")
}

/// The kinds of a body's faces and edges, for the details.
pub(crate) fn kinds(body: &BodyReport) -> String {
    let faces: usize = body.surfaces.values().sum();
    let listed: Vec<String> = body.surfaces.iter().map(|(kind, n)| format!("{n} {}", surface(*kind))).collect();
    format!("{faces} faces ({}), {} edges", listed.join(", "), body.edges)
}

fn surface(kind: soliddraft_kernel_api::SurfaceKind) -> &'static str {
    use soliddraft_kernel_api::SurfaceKind::*;
    match kind {
        Plane => "flat",
        Cylinder => "cylindrical",
        Cone => "conical",
        Sphere => "spherical",
        Torus => "toroidal",
        Spline => "freeform",
        Other => "of another shape",
    }
}

#[cfg(test)]
mod tests {
    use super::super::measure::Place;
    use super::*;

    fn body(exact: bool, off: &[f64]) -> BodyReport {
        BodyReport {
            solid: true,
            field: false,
            exact,
            places: off.iter().map(|mm| Place { mm: *mm, at: [0.0; 3], name: "An edge".into() }).collect(),
            at_most_mm: None,
            edges: 12,
            unmeasured: 0,
            surfaces: Default::default(),
            curves: Default::default(),
            mass: Err(String::new()),
            density_kg_m3: None,
        }
    }

    fn report(bodies: Vec<BodyReport>) -> PartReport {
        PartReport { bodies, built_here: false }
    }

    #[test]
    fn a_distance_is_rounded_up_to_two_digits() {
        let said = [0.00001, 0.00412, 0.0101, 0.25, 1.21, 12.3].map(length);
        assert_eq!(said, ["less than 0.0001 mm", "0.0042 mm", "0.011 mm", "0.25 mm", "1.3 mm", "13 mm"]);
    }

    #[test]
    fn the_sentence_never_claims_more_than_was_measured() {
        let it = "This part";
        assert_eq!(part(&report(vec![body(true, &[])]), it), "This part is exact.");
        let two = report(vec![body(false, &[0.004]), body(false, &[0.02, 0.001])]);
        assert_eq!(part(&two, it), "This part is not exact: its faces meet to within about 0.02 mm.");
        let some = BodyReport { unmeasured: 3, at_most_mm: Some(0.01), ..body(false, &[0.002]) };
        assert_eq!(
            part(&report(vec![some]), it),
            "This part is not exact: its faces meet to within about 0.002 mm, and never worse than 0.01 mm. \
             3 edges could not be measured."
        );
        assert!(part(&report(vec![body(false, &[])]), it).contains("could not be measured"));
        let sheet = BodyReport { solid: false, ..body(true, &[]) };
        assert_eq!(part(&report(vec![sheet]), it), "This part is exact. It is surfaces, not a solid.");
    }

    #[test]
    fn a_gap_too_small_to_matter_is_not_made_much_of() {
        let tiny = || Ok(report(vec![body(false, &[0.00002])]));
        let said = part(&tiny().unwrap(), "This part");
        assert_eq!(said, "This part is as good as exact: its faces meet to within less than 0.0001 mm.");
        let (a, b): (_, Result<PartReport, String>) = (tiny(), tiny());
        assert!(assembly(&[("rod", &a), ("nut", &b)]).starts_with("All 2 parts are as good as exact:"));
    }

    #[test]
    fn an_assembly_names_its_least_precise_part() {
        let (exact, near, far) = (
            Ok(report(vec![body(true, &[])])),
            Ok(report(vec![body(false, &[0.001])])),
            Ok(report(vec![body(false, &[0.03])])),
        );
        let unread = Err("no".to_owned());
        assert_eq!(assembly(&[("rod", &exact), ("nut", &exact)]), "All 2 parts are exact.");
        assert_eq!(
            assembly(&[("rod", &exact), ("nut", &near), ("plate", &far), ("bolt", &unread)]),
            "1 of 4 parts is exact. The least precise is plate: its faces meet to within about 0.03 mm. \
             1 part could not be measured."
        );
        assert_eq!(
            assembly(&[("rod", &exact), ("nut", &exact), ("bolt", &unread)]),
            "2 of 3 parts are exact. 1 part could not be measured."
        );
        assert_eq!(assembly(&[("plate", &far)]), part(far.as_ref().unwrap(), "plate"));
    }

    #[test]
    fn exact_fitted_surfaces_and_unmeasured_parts_are_counted_apart() {
        let of = |bodies| -> Result<PartReport, String> { Ok(report(bodies)) };
        let exact = of(vec![body(true, &[])]);
        let skin = of(vec![BodyReport { solid: false, ..body(true, &[]) }]);
        let fitted = of(vec![body(true, &[0.05])]);
        let (near, tiny) = (of(vec![body(false, &[0.001])]), of(vec![body(false, &[0.00002])]));
        let blank = of(vec![body(false, &[])]);
        let says = |parts: &[(&str, &Result<PartReport, String>)], said: &str| assert_eq!(assembly(parts), said);
        says(&[("plate", &exact), ("skin", &skin)], "All 2 parts are exact. skin is surfaces, not a solid.");
        let worst = "The least precise is cap: it has faces fitted to within 0.05 mm.";
        says(&[("plate", &exact), ("cap", &fitted)], &format!("1 of 2 parts is exact. {worst}"));
        for other in [&near, &tiny] {
            says(&[("rod", other), ("cap", &fitted)], &format!("None of the 2 parts is exact. {worst}"));
        }
        let unknown = "How well the faces meet could not be measured everywhere in 1 part.";
        says(&[("plate", &exact), ("blob", &blank)], &format!("1 of 2 parts is exact. {unknown}"));
        assert!(assembly(&[("blob", &blank), ("rod", &near)]).contains("The least precise is rod"));
        let both = report(vec![body(false, &[0.001]), body(true, &[0.05])]);
        assert_eq!(
            part(&both, "This part"),
            "This part is not exact: its faces meet to within about 0.001 mm. It has faces fitted to within 0.05 mm."
        );
    }
}
