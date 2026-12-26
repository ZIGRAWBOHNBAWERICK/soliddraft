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

/// How precise one part is, in a sentence about `it`: "This part" or its name.
pub(crate) fn part(report: &PartReport, it: &str) -> String {
    if report.bodies.iter().any(|b| b.field) {
        return format!("{it} is a lattice or a field: how close it comes is set when you export it.");
    }
    let sheet = report.bodies.iter().any(|b| !b.solid);
    let shape = if sheet { " It is surfaces, not a solid." } else { "" };
    let worst = report.worst().map(|place| place.mm);
    if report.bodies.iter().all(|b| b.exact) {
        return match worst {
            None => format!("{it} is exact.{shape}"),
            Some(mm) => format!("{it} is exact, except for faces fitted to within {}.{shape}", length(mm)),
        };
    }
    let Some(worst) = worst else {
        return format!("{it} is not exact, and how well its faces meet could not be measured.{shape}");
    };
    if worst < LEAST && report.unmeasured() == 0 {
        return format!("{it} is as good as exact: its faces meet to within {}.{shape}", length(worst));
    }
    let sure = report.at_most_mm().map(|most| format!(", and never worse than {}", length(most.max(worst))));
    let rest = match report.unmeasured() {
        0 => String::new(),
        1 => " One edge could not be measured.".into(),
        n => format!(" {n} edges could not be measured."),
    };
    format!("{it} is not exact: its faces meet to within {}{}.{rest}{shape}", about(worst), sure.unwrap_or_default())
}

/// How precise an assembly is: what its parts are, and the least precise of them.
pub(crate) fn assembly(parts: &[(&str, &Result<PartReport, String>)]) -> String {
    let count = |n: usize| if n == 1 { "1 part".to_owned() } else { format!("{n} parts") };
    let read: Vec<(&str, &PartReport)> = parts.iter().filter_map(|(name, r)| Some((*name, r.as_ref().ok()?))).collect();
    let failed = parts.len() - read.len();
    let exact = read.iter().filter(|(_, r)| r.exact()).count();
    let left = match failed {
        0 => String::new(),
        n => format!(" {} could not be measured.", count(n)),
    };
    if read.is_empty() {
        return format!("No part of this assembly could be measured.{}", if failed > 1 { left } else { String::new() });
    }
    let good = |r: &PartReport| r.exact() || (r.unmeasured() == 0 && r.worst().is_some_and(|p| p.mm < LEAST));
    if exact < read.len() && read.iter().all(|(_, r)| good(r)) {
        let (which, their) = match read.len() {
            1 => ("Its part is".to_owned(), "its"),
            n => (format!("All {n} parts are"), "their"),
        };
        return format!("{which} as good as exact: {their} faces meet to within {}.{left}", length(0.0));
    }
    let head = match (exact, read.len()) {
        (n, all) if n == all => {
            return if all == 1 {
                format!("Its part is exact.{left}")
            } else {
                format!("All {all} parts are exact.{left}")
            };
        }
        (0, 1) => String::new(),
        (0, all) => format!("None of the {all} parts is exact. "),
        (n, all) => format!("{n} of {all} parts {} exact. ", if n == 1 { "is" } else { "are" }),
    };
    let off = |r: &PartReport| r.worst().map_or(-1.0, |p| p.mm);
    let inexact = read.iter().filter(|(_, r)| !r.exact());
    let worst = inexact.max_by(|a, b| off(a.1).total_cmp(&off(b.1)));
    let least = worst.map(|(name, r)| match r.worst().filter(|_| r.bodies.iter().any(|b| !b.exact)) {
        Some(place) => format!("The least precise is {name}: its faces meet to within {}.", about(place.mm)),
        None => part(r, name),
    });
    format!("{head}{}{left}", least.unwrap_or_default())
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
            "1 of 3 parts is exact. The least precise is plate: its faces meet to within about 0.03 mm. \
             1 part could not be measured."
        );
    }
}
