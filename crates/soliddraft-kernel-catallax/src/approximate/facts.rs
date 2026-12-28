//! What an opened file says of all its bodies, gathered once for the file: how far off the file
//! itself says its points may be, and where each body's measurements are kept.

use std::collections::HashMap;
use std::ops::Range;

use catallax_import::geometry_source::{EntityId, ParsedStep};
use catallax_import::tolerant::admission::{EntityTolerance, NativeTrim, SampledCheck, TolerantEvidence};
use catallax_import::tolerant::opened::OpenedStep;
use catallax_numbers::Decider;

/// The places of each body's rows in a list that holds those of every body, one after another.
type Rows = HashMap<String, Vec<Range<usize>>>;

#[derive(Debug, Default)]
pub(crate) struct FileFacts {
    /// How far off the file says its points may be, in millimetres.
    pub(super) states_mm: Option<f64>,
    trims: Rows,
    tolerances: Rows,
    checks: Rows,
}

impl FileFacts {
    pub(crate) fn of(opened: &OpenedStep, source: &[u8]) -> Self {
        let mut facts =
            opened.tolerant_admission().map_or_else(Self::default, |import| Self::of_evidence(import.evidence()));
        facts.states_mm = opened.parsed_source().and_then(|parsed| stated(source, parsed));
        facts
    }

    pub(super) fn of_evidence(evidence: &TolerantEvidence) -> Self {
        Self {
            states_mm: None,
            trims: rows(evidence.native_trims.iter().map(|row| row.body.as_str())),
            tolerances: rows(evidence.tolerances.iter().map(|row| row.body.as_str())),
            checks: rows(evidence.sampled_checks.iter().map(|row| row.body.as_str())),
        }
    }

    pub(super) fn trims<'a>(
        &'a self,
        evidence: &'a TolerantEvidence,
        body: &str,
    ) -> impl Iterator<Item = &'a NativeTrim> + use<'a> {
        self.trims.get(body).into_iter().flatten().flat_map(|rows| &evidence.native_trims[rows.clone()])
    }

    pub(super) fn tolerances<'a>(
        &'a self,
        evidence: &'a TolerantEvidence,
        body: &str,
    ) -> impl Iterator<Item = &'a EntityTolerance> + use<'a> {
        self.tolerances.get(body).into_iter().flatten().flat_map(|rows| &evidence.tolerances[rows.clone()])
    }

    pub(super) fn checks<'a>(
        &'a self,
        evidence: &'a TolerantEvidence,
        body: &str,
    ) -> impl Iterator<Item = &'a SampledCheck> + use<'a> {
        self.checks.get(body).into_iter().flatten().flat_map(|rows| &evidence.sampled_checks[rows.clone()])
    }
}

fn rows<'a>(bodies: impl Iterator<Item = &'a str>) -> Rows {
    let mut rows = Rows::new();
    let mut run: Option<(&str, usize)> = None;
    let mut end = 0;
    for (place, body) in bodies.enumerate() {
        if run.is_none_or(|(own, _)| own != body)
            && let Some((own, start)) = run.replace((body, place))
        {
            rows.entry(own.to_owned()).or_default().push(start..place);
        }
        end = place + 1;
    }
    if let Some((own, start)) = run {
        rows.entry(own.to_owned()).or_default().push(start..end);
    }
    rows
}

/// How far off the file says its points may be, in millimetres: the most that any of its contexts
/// in space says, each in its own unit. Placing an assembly gives every body the context of the
/// first, so where they differ it is not known which is whose, and only the most holds for all.
fn stated(source: &[u8], parsed: &ParsedStep) -> Option<f64> {
    let text = String::from_utf8_lossy(source);
    let written: HashMap<EntityId, (f64, EntityId)> =
        statements_with(&text, "UNCERTAINTY_MEASURE_WITH_UNIT").filter_map(|said| uncertainty(&said)).collect();
    let mut dec = Decider::default();
    let mut most = None;
    for said in statements_with(&text, "GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT") {
        let Some(id) = number_of(&said) else { continue };
        let Ok(context) = parsed.representation_context(id) else { continue };
        let Ok(units) = parsed.context_units(id, &mut dec) else { continue };
        let Some(scale) = units.length_mm.filter(|_| context.dimension != Some(2)) else { continue };
        // A number in a unit that is not the context's own is left out.
        let own = context.uncertainties.iter().filter_map(|id| written.get(id));
        let own = own.filter(|(_, unit)| context.units.contains(unit)).map(|(value, _)| value * scale.to_f64_nearest());
        most = own.filter(|mm| mm.is_finite() && *mm > 0.0).chain(most).max_by(f64::total_cmp);
    }
    most
}

/// The statements that hold this word, without their blanks. Catallax gives the numbers a context
/// refers to and not what they say, so that is read from the text.
fn statements_with<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = String> + 'a {
    text.match_indices(word).map(|(at, _)| {
        let start = text[..at].rfind(';').map_or(0, |end| end + 1);
        let end = text[at..].find(';').map_or(text.len(), |end| at + end);
        text[start..end].chars().filter(|c| !c.is_whitespace()).collect()
    })
}

/// The number of a statement. A comment may stand before it.
fn number_of(statement: &str) -> Option<EntityId> {
    statement.split_once('=')?.0.rsplit_once('#')?.1.parse().ok()
}

/// Reads `#1=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-5),#2,...)`, or the same in parts.
fn uncertainty(statement: &str) -> Option<(EntityId, (f64, EntityId))> {
    let id = number_of(statement)?;
    let (value, rest) = statement.split_once("LENGTH_MEASURE(")?.1.split_once(')')?;
    let unit: String = rest.strip_prefix(",#")?.chars().take_while(char::is_ascii_digit).collect();
    Some((id, (value.parse().ok()?, unit.parse().ok()?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_uncertainty_is_read_in_either_way_files_write_it() {
        let text = "DATA;\n/* made */ #7 = UNCERTAINTY_MEASURE_WITH_UNIT( LENGTH_MEASURE( 1.E-05 ), #3, 'distance_accuracy_value', 'a;b' );\n\
            #8=(LENGTH_MEASURE_WITH_UNIT()MEASURE_WITH_UNIT(LENGTH_MEASURE(0.02),#4)UNCERTAINTY_MEASURE_WITH_UNIT('',''));\n\
            #9=UNCERTAINTY_MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE(1.),#5,'','');\n";
        let found: Vec<_> =
            statements_with(text, "UNCERTAINTY_MEASURE_WITH_UNIT").filter_map(|said| uncertainty(&said)).collect();
        assert_eq!(found, [(7, (1e-5, 3)), (8, (0.02, 4))]);
    }

    /// Each number is in the unit of its own context, here metres and inches, and the most stands
    /// for the file. What is said of a surface's own parameters is of no point in space.
    #[test]
    fn a_file_is_as_far_off_as_its_contexts_say() {
        let text = "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('','',(''),(''),'','','');\n\
            FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n\
            #1=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT($,.METRE.));\n#2=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));\n\
            #3=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(25.4),#2);\n\
            #4=DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.);\n\
            #5=(CONVERSION_BASED_UNIT('INCH',#3)LENGTH_UNIT()NAMED_UNIT(#4));\n\
            #6=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-5),#1,'distance_accuracy_value','');\n\
            #7=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-4),#5,'distance_accuracy_value','');\n\
            #8=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#6))GLOBAL_UNIT_ASSIGNED_CONTEXT((#1))REPRESENTATION_CONTEXT('',''));\n\
            #9=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#7))GLOBAL_UNIT_ASSIGNED_CONTEXT((#5))REPRESENTATION_CONTEXT('',''));\n\
            #10=(GEOMETRIC_REPRESENTATION_CONTEXT(2)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#11))GLOBAL_UNIT_ASSIGNED_CONTEXT((#2))REPRESENTATION_CONTEXT('',''));\n\
            #11=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(5.),#2,'distance_accuracy_value','');\n\
            ENDSEC;\nEND-ISO-10303-21;\n";
        let says = |text: &str| {
            let parsed = ParsedStep::read(text.as_bytes(), &mut Decider::default()).unwrap();
            stated(text.as_bytes(), &parsed)
        };
        assert!((says(text).unwrap() - 0.01).abs() < 1e-12, "{:?}", says(text));
        let inches = text.replacen("GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#6))", "", 1);
        assert!((says(&inches).unwrap() - 0.00254).abs() < 1e-12, "{:?}", says(&inches));
        let silent = inches.replacen("GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#7))", "", 1);
        assert_eq!(says(&silent), None);
    }

    #[test]
    fn rows_of_a_body_are_found_wherever_they_stand() {
        let found = rows(["a", "a", "b", "a"].into_iter());
        assert_eq!(found["a"], [0..2, 3..4]);
        assert_eq!(found["b"].first(), Some(&(2..3)));
    }
}
