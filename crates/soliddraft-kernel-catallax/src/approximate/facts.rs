//! What an opened file says of all its bodies, gathered once for the file: how far off the file
//! itself says each body's points may be, and where each body's measurements are kept.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use catallax_import::geometry_source::{EntityId, ParsedStep};
use catallax_import::tolerant::admission::{EntityTolerance, NativeTrim, TolerantEvidence};
use catallax_import::tolerant::opened::OpenedStep;
use catallax_numbers::Decider;

const UNCERTAINTY: &str = "UNCERTAINTY_MEASURE_WITH_UNIT";

/// The places of each body's rows in a list that holds those of every body, one after another.
type Rows = HashMap<String, Vec<Range<usize>>>;

#[derive(Debug, Default)]
pub(crate) struct FileFacts {
    /// By the name of the body, in millimetres.
    states: HashMap<String, f64>,
    trims: Rows,
    tolerances: Rows,
}

impl FileFacts {
    pub(crate) fn of(opened: &OpenedStep, source: &[u8]) -> Self {
        let mut facts =
            opened.tolerant_admission().map_or_else(Self::default, |import| Self::of_evidence(import.evidence()));
        if let Some(parsed) = opened.parsed_source() {
            let bodies = opened.source().bodies().iter().map(|body| body.name());
            facts.states = stated(source, parsed, bodies);
        }
        facts
    }

    pub(super) fn of_evidence(evidence: &TolerantEvidence) -> Self {
        Self {
            states: HashMap::new(),
            trims: rows(evidence.native_trims.iter().map(|row| row.body.as_str())),
            tolerances: rows(evidence.tolerances.iter().map(|row| row.body.as_str())),
        }
    }

    /// How far off the file says the points of a body may be, in millimetres.
    pub(crate) fn states(&self, body: &str) -> Option<f64> {
        self.states.get(body).copied()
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

/// The length uncertainty of the context each body is given in, in millimetres. A context's
/// uncertainty in a unit that is not the context's own is left out.
fn stated<'a>(source: &[u8], parsed: &ParsedStep, bodies: impl Iterator<Item = &'a str>) -> HashMap<String, f64> {
    let written = written(source);
    if written.is_empty() {
        return HashMap::new();
    }
    let bodies: HashSet<EntityId> = bodies.filter_map(|name| name.strip_prefix('#')?.parse().ok()).collect();
    let mut dec = Decider::default();
    let mut contexts: BTreeMap<EntityId, Option<f64>> = BTreeMap::new();
    let mut of_context = |id: EntityId| {
        let context = parsed.representation_context(id).ok()?;
        let scale = parsed.context_units(id, &mut dec).ok()?.length_mm?.to_f64_nearest();
        let own = context.uncertainties.iter().filter_map(|id| written.get(id));
        let own = own.filter(|(_, unit)| context.units.contains(unit)).map(|(value, _)| value * scale);
        own.filter(|mm| mm.is_finite() && *mm > 0.0).max_by(f64::total_cmp)
    };
    let mut stated: HashMap<String, f64> = HashMap::new();
    for id in parsed.entities() {
        let holds = |types: Vec<&str>| types.iter().any(|kind| kind.ends_with("REPRESENTATION"));
        if !parsed.entity_types(id).is_ok_and(holds) {
            continue;
        }
        let Ok(representation) = parsed.representation(id) else { continue };
        for body in representation.items.iter().filter(|item| bodies.contains(item)) {
            let context = representation.context;
            if let Some(mm) = *contexts.entry(context).or_insert_with(|| of_context(context)) {
                let most = stated.entry(format!("#{body}")).or_insert(mm);
                *most = most.max(mm);
            }
        }
    }
    stated
}

/// Each length uncertainty the file writes, by its number: the value as written and its unit.
/// Catallax gives the numbers a context refers to and not what they say.
fn written(source: &[u8]) -> HashMap<EntityId, (f64, EntityId)> {
    let text = String::from_utf8_lossy(source);
    let mut found = HashMap::new();
    for (at, _) in text.match_indices(UNCERTAINTY) {
        let start = text[..at].rfind(';').map_or(0, |end| end + 1);
        let end = text[at..].find(';').map_or(text.len(), |end| at + end);
        let statement: String = text[start..end].chars().filter(|c| !c.is_whitespace()).collect();
        found.extend(uncertainty(&statement));
    }
    found
}

/// Reads `#1=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-5),#2,...)`, or the same in parts.
fn uncertainty(statement: &str) -> Option<(EntityId, (f64, EntityId))> {
    let (id, rest) = statement.split_once('=')?;
    // A comment may stand before the number.
    let id = id.rsplit_once('#')?.1.parse().ok()?;
    let (value, rest) = rest.split_once("LENGTH_MEASURE(")?.1.split_once(')')?;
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
        let found = written(text.as_bytes());
        assert_eq!(found.len(), 2);
        assert_eq!((found[&7], found[&8]), ((1e-5, 3), (0.02, 4)));
    }

    /// The number is in the unit of the body's own context, here metres and inches.
    #[test]
    fn a_body_is_as_far_off_as_its_own_context_says() {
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
            #20=MANIFOLD_SOLID_BREP('',#30);\n#21=MANIFOLD_SOLID_BREP('',#31);\n#22=MANIFOLD_SOLID_BREP('',#32);\n\
            #40=ADVANCED_BREP_SHAPE_REPRESENTATION('',(#20),#8);\n\
            #41=ADVANCED_BREP_SHAPE_REPRESENTATION('',(#21),#9);\nENDSEC;\nEND-ISO-10303-21;\n";
        let parsed = ParsedStep::read(text.as_bytes(), &mut Decider::default()).unwrap();
        let found = stated(text.as_bytes(), &parsed, ["#20", "#21", "#22"].into_iter());
        assert!((found["#20"] - 0.01).abs() < 1e-12 && (found["#21"] - 0.00254).abs() < 1e-12, "{found:?}");
        assert_eq!(found.get("#22"), None, "no context, so nothing is said of it");
    }

    #[test]
    fn rows_of_a_body_are_found_wherever_they_stand() {
        let found = rows(["a", "a", "b", "a"].into_iter());
        assert_eq!(found["a"], [0..2, 3..4]);
        assert_eq!(found["b"], [2..3]);
    }
}
