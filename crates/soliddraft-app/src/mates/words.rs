//! Why a mate is refused, for the person making it: what is in the way and what to do. The
//! solver's code decides the words. Only a proven conflict is called one: a solve that found no
//! placement, or stopped, says that and gives no cause.

use soliddraft_assembly::{AssemblyDocument, MateRefusal, OccurrencePath, RefusalCode, SolverStatus};

/// What became of the parts the last edit of the mates would have buried in others.
pub(crate) fn reached(doc: &AssemblyDocument) -> Option<String> {
    let names = |paths: &[OccurrencePath]| -> Vec<String> {
        let listed = doc.listed_labels();
        paths.iter().filter_map(|p| doc.table().find(p)).map(|row| listed[row.0 as usize].clone()).collect()
    };
    let reach = doc.reach();
    let (cleared, stuck, buried) = (names(&reach.cleared), names(&reach.stuck), names(&reach.buried));
    let mut said = Vec::new();
    if !cleared.is_empty() {
        let was = if cleared.len() == 1 { "was" } else { "were" };
        said.push(format!("{} {was} moved clear of the parts around.", list(&cleared)));
    }
    if !stuck.is_empty() {
        let is = if stuck.len() == 1 { "is" } else { "are" };
        said.push(format!(
            "{} {is} inside another part and could not be moved clear. Move it or change a mate.",
            list(&stuck)
        ));
    }
    if !buried.is_empty() {
        let is = if buried.len() == 1 { "is" } else { "are" };
        said.push(format!("{} {is} now inside another part or hidden by others.", list(&buried)));
    }
    (!said.is_empty()).then(|| said.join(" "))
}

/// Which mates do not hold where the parts are, when there are any. More than three are counted.
pub(crate) fn broken(solver: &SolverStatus) -> Option<String> {
    match &solver.broken[..] {
        [] => None,
        [one] => Some(format!("{one} does not hold")),
        few if few.len() <= 3 => Some(format!("{} do not hold", list(few))),
        many => Some(format!("{} mates do not hold", many.len())),
    }
}

/// `refusal` of a change to mates that are there already, such as another value or a flip.
pub(crate) fn unchanged(refusal: &MateRefusal) -> String {
    use RefusalCode as C;
    match refusal.code {
        C::OverConstrained => match &refusal.mates[..] {
            [] => "The mates cannot all hold with this change, so nothing changed.".into(),
            [one] => format!("{one} cannot hold with this change, so nothing changed."),
            many => format!("{} cannot all hold with this change, so nothing changed.", list(many)),
        },
        // It went part of the way and stopped, and its message says what stops there.
        C::Uncertified if refusal.reached.is_some() => sentence(&refusal.message),
        C::Uncertified | C::UncertainRank | C::TooLarge => match &refusal.mates[..] {
            [] => "The mates could not be worked out with this change, so nothing changed.".into(),
            named => format!("{} could not be worked out with this change, so nothing changed.", list(named)),
        },
        C::UnsupportedPlacement => {
            "One of these parts stands at an angle this mate cannot hold, so nothing changed.".into()
        }
        C::DanglingReference | C::NoSuchFace | C::AmbiguousReference => {
            "A mate has lost its face, so the mates cannot be worked out. Give it another face or delete it.".into()
        }
        _ => refused(refusal, refusal.mates.first().map_or("", String::as_str), false),
    }
}

/// `refusal` of the mate that would be called `name`, of a type that `flips` or not.
pub(crate) fn refused(refusal: &MateRefusal, name: &str, flips: bool) -> String {
    use RefusalCode as C;
    let flip = |then: &str| if flips { format!("Flip it, {then}") } else { sentence(then.trim_start_matches("or ")) };
    let others: Vec<&str> = refusal.mates.iter().map(String::as_str).filter(|m| *m != name).collect();
    match refusal.code {
        C::OverConstrained if !others.is_empty() => {
            let (those, them) = if others.len() == 1 { ("holds", "it") } else { ("hold", "one of them") };
            format!(
                "This does not fit: {} already {those} these parts another way. {}",
                list(&others),
                flip(&format!("pick another face, or change {them}."))
            )
        }
        C::OverConstrained => {
            format!("These two cannot be brought together this way. {}", flip("or choose another type."))
        }
        C::Uncertified if !others.is_empty() => {
            let them = if others.len() == 1 { "it" } else { "one of them" };
            let try_this = flip(&format!("pick another face, or change {them}."));
            format!("No place was found that fits both this and {}. {try_this}", list(&others))
        }
        C::Uncertified | C::UncertainRank | C::TooLarge => {
            format!("This mate could not be worked out. {}", flip("or choose another type."))
        }
        C::UnsupportedPlacement => {
            "One of these parts stands at an angle this type cannot hold. Choose another type.".into()
        }
        C::DanglingReference | C::NoSuchFace | C::AmbiguousReference => {
            "One of the picked faces could not be found again on its part. Pick it again.".into()
        }
        C::ProofUnavailable => {
            "The shape of one of these parts could not be read. Put its file back if it was moved, or Update the \
             assembly if it has changed, and try again."
                .into()
        }
        _ => sentence(refusal.message.strip_prefix(&format!("{name}: ")).unwrap_or(&refusal.message)),
    }
}

/// Why what was clicked cannot be mated.
pub(crate) fn unusable(refusal: Option<&MateRefusal>) -> String {
    match refusal.map(|r| r.code) {
        Some(RefusalCode::Invalid) => refusal.map(|r| sentence(&r.message)).unwrap_or_default(),
        _ => "This could not be used for a mate. Pick a flat or round face, a straight or round edge, or a corner."
            .into(),
    }
}

/// "A", "A and B" or "A, B and C".
fn list<S: AsRef<str>>(names: &[S]) -> String {
    let names: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
    match &names[..] {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// `text` as a sentence, in the app's words for a shape.
fn sentence(text: &str) -> String {
    let text = crate::geometry_message::for_user(text);
    let mut letters = text.chars();
    let mut out: String = letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use soliddraft_assembly::SolverState;

    fn refusal(code: RefusalCode, mates: &[&str]) -> MateRefusal {
        let mates = mates.iter().map(|m| (*m).to_owned()).collect();
        MateRefusal { mates, ..MateRefusal::new(code, "the solver's own words") }
    }

    /// The mates that do not hold are named, or counted when they are many.
    #[test]
    fn mates_that_do_not_hold_are_named() {
        let said = |names: &[&str]| {
            broken(&SolverStatus {
                state: SolverState::Error,
                remaining_dof: 0,
                free: Vec::new(),
                bounded: Vec::new(),
                broken: names.iter().map(|name| (*name).to_owned()).collect(),
                diagnostics: vec!["the solver's own words".into()],
            })
        };
        assert_eq!(said(&[]), None);
        assert_eq!(said(&["Lock1"]).as_deref(), Some("Lock1 does not hold"));
        assert_eq!(said(&["Lock1", "Gear1"]).as_deref(), Some("Lock1 and Gear1 do not hold"));
        assert_eq!(said(&["A", "B", "C", "D"]).as_deref(), Some("4 mates do not hold"));
    }

    /// Only a proven conflict blames the other mates.
    #[test]
    fn only_a_conflict_is_called_one() {
        let said = |code| refused(&refusal(code, &["Hinge1", "New"]), "New", true);
        let conflict = said(RefusalCode::OverConstrained);
        assert!(conflict.contains("Hinge1 already holds these parts another way"), "{conflict}");
        let unknown = said(RefusalCode::Uncertified);
        assert!(unknown.starts_with("No place was found that fits both this and Hinge1."), "{unknown}");
        for code in [RefusalCode::UncertainRank, RefusalCode::TooLarge] {
            assert_eq!(said(code), "This mate could not be worked out. Flip it, or choose another type.");
            let changed = unchanged(&refusal(code, &["Hinge1"]));
            assert_eq!(changed, "Hinge1 could not be worked out with this change, so nothing changed.");
        }
        let changed = unchanged(&refusal(RefusalCode::OverConstrained, &["Hinge1"]));
        assert_eq!(changed, "Hinge1 cannot hold with this change, so nothing changed.");
        assert_eq!(said(RefusalCode::UnsupportedMotion), "The solver's own words.");
    }
}
