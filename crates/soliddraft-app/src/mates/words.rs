//! Why a mate is refused, for the person making it: what is in the way and what to do.

use soliddraft_assembly::{MateRefusal, RefusalCode};

/// `refusal` of the mate that would be called `name`, of a type that `flips` or not.
pub(crate) fn refused(refusal: &MateRefusal, name: &str, flips: bool) -> String {
    use RefusalCode as C;
    let flip = |then: &str| if flips { format!("Flip it, {then}") } else { sentence(then.trim_start_matches("or ")) };
    let others: Vec<&str> = refusal.mates.iter().map(String::as_str).filter(|m| *m != name).collect();
    match refusal.code {
        C::OverConstrained | C::Uncertified if !others.is_empty() => {
            let (those, them) = if others.len() == 1 { ("holds", "it") } else { ("hold", "one of them") };
            format!(
                "This does not fit: {} already {those} these parts another way. {}",
                list(&others),
                flip(&format!("pick another face, or change {them}."))
            )
        }
        C::OverConstrained | C::Uncertified | C::UncertainRank | C::UnsupportedMotion | C::TooLarge => {
            format!("These two cannot be brought together this way. {}", flip("or choose another type."))
        }
        C::UnsupportedPlacement => {
            "One of these parts stands at an angle this type cannot hold yet. Choose another type.".into()
        }
        C::DanglingReference | C::NoSuchFace | C::AmbiguousReference => {
            "One of the picked faces is no longer on its part. Pick it again.".into()
        }
        C::ProofUnavailable => {
            "The shape of one of these parts could not be read. Update the assembly and try again.".into()
        }
        _ => sentence(refusal.message.strip_prefix(&format!("{name}: ")).unwrap_or(&refusal.message)),
    }
}

/// Why what was clicked cannot be mated.
pub(crate) fn unusable(refusal: Option<&MateRefusal>) -> String {
    match refusal.map(|r| r.code) {
        Some(RefusalCode::ProofUnavailable) => {
            "The shape of this part could not be read, so nothing on it can be mated yet.".into()
        }
        Some(RefusalCode::Invalid) => refusal.map(|r| sentence(&r.message)).unwrap_or_default(),
        _ => "A mate needs a flat or round face, a straight or round edge, or a corner. This is none of them.".into(),
    }
}

/// "A", "A and B" or "A, B and C".
fn list(names: &[&str]) -> String {
    match names {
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
