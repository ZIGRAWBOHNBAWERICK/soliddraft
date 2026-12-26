//! Geometry refusals in the interface. Diagnostics retain the original reason.

use soliddraft_kernel_api::cannot;

/// What the user reads for a kernel or backend `message`: plain words, never a code or an
/// id, and never proof wording such as "certified" or "proved", which kernel text can carry.
/// Every message on screen goes through here, so a reason nobody has worded yet still reads as
/// one.
pub fn for_user(message: &str) -> String {
    let plain = translate(message);
    if says_proof(&plain) || shows_code(&plain) { UNAVAILABLE.into() } else { plain }
}

/// The line for a refusal with no plainer words of its own.
const UNAVAILABLE: &str = "This cannot be done with the selected shape, so try other faces, edges or sizes.";

/// Whether `text` shows a kernel code such as `boolean.classify-ambiguous` or an entity id such
/// as `face#1674`. A file name such as `top-plate.step` is neither.
fn shows_code(text: &str) -> bool {
    text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ':' | ';' | '"')).any(|word| {
        let word = word.trim_end_matches('.');
        let id = word.split_once('#').is_some_and(|(kind, number)| {
            ["face", "edge", "vertex", "body"].contains(&kind) && number.bytes().all(|b| b.is_ascii_digit())
        });
        let code = word.split_once('.').is_some_and(|(family, code)| {
            KERNEL_FAMILIES.contains(&family)
                && code.contains('-')
                && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
        });
        id || code
    })
}

/// The first words of the kernel's codes.
const KERNEL_FAMILIES: [&str; 32] = [
    "app",
    "application",
    "blend",
    "boolean",
    "chamfer",
    "compare",
    "deform",
    "direct",
    "distance",
    "draft",
    "extrude",
    "features",
    "field",
    "fillet",
    "gyroid",
    "hole",
    "iges",
    "import",
    "intersect",
    "lattice",
    "loft",
    "measure",
    "mesh",
    "numbers",
    "offset",
    "pattern",
    "print",
    "recipe",
    "shapes",
    "step",
    "sweep",
    "topology",
];

/// Whether `text` uses proof, check or certification wording.
fn says_proof(text: &str) -> bool {
    let text = text.to_lowercase();
    text.contains("certif")
        || text.contains("proved")
        || text.contains("proven")
        || text.contains("unprov")
        || text.contains("verified")
        || text.contains("not checked")
        || text.contains("proof")
}

/// A graded field's endpoint outside the range the field supports, with that range.
fn grade_range(message: &str) -> Option<String> {
    let (_, rest) = message.split_once("grade endpoint ")?;
    let (value, rest) = rest.split_once(" is outside the ")?;
    let (_, range) = rest.split_once("range ")?;
    Some(format!(
        "The grade endpoint {value} is outside the supported range {}. Choose an endpoint inside it.",
        range.trim()
    ))
}

fn translate(message: &str) -> String {
    if message.contains("grade-range-unsupported")
        && let Some(plain) = grade_range(message)
    {
        return plain;
    }
    if let Some((message, faces)) = message.split_once(soliddraft_model::FITS_BETWEEN)
        && !faces.trim().is_empty()
    {
        let faces = faces.trim();
        return match radius_limit(message) {
            Some(limit) => format!("A fillet this size does not fit between {faces}. Try a radius under {limit} mm."),
            None => format!("A fillet this size does not fit between {faces}. Try a smaller radius."),
        };
    }
    let (message, reaches) = match message.split_once(soliddraft_model::RUNS_INTO) {
        Some((message, faces)) => (message, Some(faces.trim())),
        None => (message, None),
    };
    if let Some(reaches) = reaches.filter(|faces| !faces.is_empty()) {
        return match radius_limit(message) {
            Some(limit) => format!("This fillet runs into {reaches}. Try a radius under {limit} mm."),
            None => format!("This fillet runs into {reaches}. Reduce the radius or round fewer edges."),
        };
    }
    if message.contains("fillet.radius-too-large") {
        return match radius_limit(message) {
            Some(limit) => format!("The radius is too large for this edge. Try a radius under {limit} mm."),
            None => "The radius is too large for this edge. Try a smaller radius.".into(),
        };
    }
    if message.contains("chamfer.") {
        fn limit(text: &str) -> Option<&str> {
            let number = if let Some(rest) = text.strip_prefix("exactly ") {
                rest.split_once(" mm")?.0
            } else {
                text.strip_prefix("in [")?.split_once(',')?.0
            };
            number.parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0).map(|_| number)
        }
        if let Some((_, rest)) = message.rsplit_once("distances stay below ")
            && let Some((a, b)) = rest.split_once(" and ")
            && let (Some(a), Some(b)) = (limit(a), limit(b))
        {
            return format!("This chamfer is too wide at the corner. Try setbacks under {a} mm and {b} mm.");
        }
        if message.contains("limit 0 mm") || message.contains("limit at 0 mm") {
            return "No chamfer at these proportions fits this corner. Change the ratio of the setbacks.".into();
        }
        if message.contains("not supported at any size") {
            return cannot("These edges cannot be chamfered together", "chamfer fewer edges at a time");
        }
        return "This chamfer cannot be made on the selected edges. Try smaller setbacks or different edges.".into();
    }
    // When the exact construction and the general one both refused, the general one's
    // reason is the one that holds: the exact one may only lack a construction.
    if let Some((exact, general)) = message.split_once(NUMERICAL_REFUSED) {
        // Unless the general one could not take the body in at all: then it said nothing
        // of the fillet, and the exact construction's reason is the one there is.
        if general.starts_with("features.numerical-embedding") {
            let plain = plain_message(exact);
            return if plain == exact { GENERIC_FILLET.into() } else { plain.into() };
        }
        let plain = plain_message(general);
        // A reason these words do not cover yet still never shows its code.
        return if plain == general { GENERIC_FILLET.into() } else { plain.into() };
    }
    plain_message(message).to_owned()
}

/// Why a face edit on an imported solid did not heal, in the user's terms.
fn direct_face(message: &str) -> &'static str {
    let says = |codes: &[&str]| codes.iter().any(|code| message.contains(code));
    if says(&["direct.support-family"]) {
        "This kind of face cannot be moved, offset or turned, so pick a flat or a round face."
    } else if says(&["direct.no-change"]) {
        "This edit leaves the face where it is. Enter a change or choose a different replacement."
    } else if says(&["direct.turn-axis"]) {
        "Choose a turn axis with a direction."
    } else if says(&["direct.radius"]) {
        "This change would shrink a round face to nothing. Try a smaller change."
    } else if says(&["direct.topology-change"]) {
        "This change would make the face meet different faces. Try a smaller change."
    } else if says(&["direct.intersection"]) {
        "The faces around this face no longer meet after this change. Try a smaller change or another face."
    } else if says(&["direct.hole-wall", "direct.hole-mouth"]) {
        "Pick a wall of the hole to remove it."
    } else if says(&["direct.fillet-family", "direct.fillet-tangency", "direct.fillet-end"]) {
        "Pick a round face to remove its round."
    } else if says(&["direct.body-kind", "direct.not-solid"]) {
        "Face edits need an imported solid."
    } else if says(&[
        "direct.neighbourhood",
        "direct.four-sided",
        "direct.planar-corner",
        "direct.boundary-curve",
        "direct.side-curve",
        "direct.edge-correspondence",
        "direct.line-repair",
    ]) {
        "The faces around this face cannot be extended to heal the gap. Try another face."
    } else {
        "These faces could not be edited and healed together. Try another face or a smaller change."
    }
}

/// A fillet refused for a reason with no plainer words of its own.
const GENERIC_FILLET: &str =
    "This fillet cannot be made on the selected edges. Reduce the radius or select different edges.";

/// What a refusal says before the general fillet construction's own reason.
const NUMERICAL_REFUSED: &str = "numerical continuation refused ";

/// The smallest radius limit a fillet refusal states, as the kernel wrote it.
fn radius_limit(message: &str) -> Option<&str> {
    message
        .split("; radius limit ")
        .skip(1)
        .filter_map(|rest| rest.split_once(" mm").map(|(n, _)| n))
        .filter(|n| n.parse::<f64>().is_ok_and(|n| n.is_finite() && n > 0.0))
        .min_by(|a, b| a.parse::<f64>().unwrap().total_cmp(&b.parse::<f64>().unwrap()))
}

/// An edit to offer when the fillet refusal gives a size limit.
pub(crate) fn suggested_fillet_radius(message: &str, requested: f64) -> Option<f64> {
    let (reason, _) = message.split_once(soliddraft_model::FITS_BETWEEN).unwrap_or((message, ""));
    let (reason, _) = reason.split_once(soliddraft_model::RUNS_INTO).unwrap_or((reason, ""));
    let limit = radius_limit(reason)?.parse::<f64>().ok()?;
    if limit >= requested {
        return None;
    }
    // Stay below face contact. At such small sizes that a hundredth would leave
    // no radius, try half the limit.
    let below = ((limit - 0.01) * 100.0).round() / 100.0;
    let radius = if below > 0.0 { below } else { limit / 2.0 };
    (radius > 0.0 && radius < limit).then_some(radius)
}

fn plain_message(message: &str) -> &str {
    if message.contains(soliddraft_kernel_api::AFTER_APPROXIMATE_BODY) {
        soliddraft_kernel_api::AFTER_APPROXIMATE_BODY
    } else if message.contains(soliddraft_model::AT_LIMIT_FACE) || message.contains(soliddraft_model::AT_START_FACE) {
        // The sweep reached the face; only joining it to the body there, or cutting it away,
        // failed.
        "Joining or cutting along this face is not supported yet. For a boss, turn Merge result off so the new \
         solid is a body of its own. For a cut, pick another face."
    } else if message.contains("direct_face failed") {
        direct_face(message)
    } else if message.contains("fillet.unsupported-end") {
        "Fillets ending here are not supported yet."
    } else if message.contains("fillet.setback-too-short") {
        "The setback must be greater than the fillet radius."
    } else if message.contains("fillet.setback-too-long") {
        "The setback does not fit on the selected edges. Use a smaller setback, or shorten it on short edges."
    } else if message.contains("fillet.unsupported-corner") {
        "Fillets meeting at this corner are not supported yet."
    } else if message.contains("fillet.contact-off-face") {
        "The fillet would leave the selected faces. Reduce the radius or choose different edges."
    } else if message.contains("fillet.unsupported-overflow") {
        overflow(message)
    } else if message.contains("fillet.unsupported-contact") {
        "This edge and radius cannot be rounded together. Try a smaller radius or a different edge."
    } else if message.contains("fillet.unsupported-topology") {
        "This selection does not define a supported sharp edge. Choose a different edge."
    } else if message.contains("features.numerical-fillet-network")
        || message.contains("features.numerical-fillet-closure")
        || message.contains("fillet.numerical-chain")
    {
        "Rounding these edges together is not supported yet. Select different edges."
    } else if message.contains("fillet.numerical-contact") {
        "The fillet cannot roll along this edge at this radius. Try a different radius or select different edges."
    } else if message.contains("shapes.rational-atlas") || message.contains("fillet.fitting") {
        "The fillet surface could not be fitted along these edges. Try a different radius or select different edges."
    } else if message.contains("features.numerical-") || message.contains("fillet.numerical-") {
        "This fillet cannot be made on the selected edges. Reduce the radius or select different edges."
    } else if message.contains("recipe.ambiguous-reference") {
        "This selection matches more than one edge or face. Pick the intended edge or face again."
    } else if message.contains("draft.parallel-face-normal") {
        "Draft cannot tilt a face that lies across the pull. Pick side faces."
    } else if message.contains("draft.") && ["bore", "annul", "opening", "hole"].iter().any(|w| message.contains(w)) {
        "Draft cannot tilt this body yet: it has more than one opening along the pull."
    } else if message.contains("draft.") {
        "Draft cannot tilt this body yet. Try other faces, or draft before the cuts."
    } else if message.contains("mesh.precision-or-budget") {
        "This shape could not be displayed. Try suppressing a feature."
    } else if message.contains("approximate_display") {
        // Catallax built an approximate body but could not sample its surfaces.
        "The approximate surfaces of this shape could not be displayed. Try a different size or select \
         different edges."
    } else if has_code(message, "measure")
        || message.contains("distance.unsupported-envelope")
        || message.contains("distance.cylinder-domain")
    {
        "This cannot be measured from what is picked, so pick flat faces, straight edges or points instead."
    } else if has_code(message, "iges") {
        "This part cannot be written as IGES, so export it as STEP."
    } else if message.contains("step.unsupported-geometry")
        || (message.contains("export_step") && message.contains("unsupported"))
    {
        "This shape cannot be written as STEP, so export STL or remove the feature that shapes it."
    } else if message.contains("numbers.geometric-gap-unproven") {
        "The faces of this shape do not close, so try a slightly different size."
    } else if message.contains("fillet failed") && message.contains("intersect.") {
        // The kernel could not cut the rounded face where it meets the faces around it.
        "The fillet could not be trimmed where it meets the faces around it. Try a different radius or select \
         different edges."
    } else if message.contains("fillet.") {
        "This fillet cannot be made on the selected edges. Reduce the radius or select different edges."
    } else if message.contains("edit.work-stopgap") {
        "This change took too long to build and was stopped. Try a simpler change."
    } else if message.contains("numbers.operation-budget") {
        "This operation reached its calculation limit. Try a simpler shape or suppress a feature."
    } else if message.contains("mass_properties") {
        "These properties could not be calculated. Try again or choose another feature."
    } else if message.contains("features.limit-missed") {
        "The sketch reaches past the start or limit face along the extrusion. Keep the sketch inside the face, or \
         pick a larger face."
    } else if message.contains("features.limit-parallel") {
        "The extrusion runs along the limit face and never reaches it. Pick another face."
    } else if message.contains("features.unsupported-curved-limit")
        || message.contains("features.unsupported-limit-surface")
    {
        "The extrusion cannot start or end on that face, so pick a flat face or give it a depth."
    } else if message.contains("Catallax")
        || message.contains("kernel")
        || message.contains("intersect.")
        || message.contains("numbers.")
    {
        UNAVAILABLE
    } else {
        message
    }
}

/// `fillet.unsupported-overflow` names several refusals, and only some of them find the
/// fillet on another face. Others find rounds of the same feature running into each
/// other, a face the kernel cannot prove clear, or a contact that runs off its own face
/// or edge, so the explanation follows the reason given.
fn overflow(message: &str) -> &'static str {
    let says = |phrases: &[&str]| phrases.iter().any(|p| message.contains(p));
    if says(&[
        "blend carriers meet",
        "two strips",
        "two blend bands",
        "another blend",
        "junction affected regions",
        "meets another corner",
        "consume a strip",
    ]) {
        "The rounded edges run into each other. Reduce the radius or round fewer edges."
    } else if says(&["reaches a neighbouring face", "intersects the blend carrier", "meets the corner's support"]) {
        "This fillet reaches another face. Reduce the radius or round fewer edges."
    } else if says(&["not proved clear", "reaches the hull", "trimmed against"]) {
        "This fillet may run into another face. Reduce the radius or round fewer edges."
    } else {
        "This fillet would have to continue past the faces beside its edge, which is not supported yet. Reduce the \
         radius or select different edges."
    }
}

/// Whether `message` carries a diagnostic code of `family`, such as
/// `measure.nonplanar-face`: the family, a dot and hyphenated lowercase words. A file
/// name such as `measure.step` is not one.
fn has_code(message: &str, family: &str) -> bool {
    message.match_indices(family).any(|(at, _)| {
        let before = message[..at].chars().next_back();
        let code = message[at + family.len()..].strip_prefix('.').unwrap_or("");
        let word: String = code.chars().take_while(|c| c.is_ascii_lowercase() || *c == '-').collect();
        !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') && word.contains('-') && !word.starts_with('-')
    })
}

#[cfg(test)]
mod tests {
    use super::{for_user, suggested_fillet_radius};

    /// A graded field's range refusal keeps its numbers and loses the kernel's proof words.
    #[test]
    fn a_grade_out_of_range_gives_the_range_in_plain_words() {
        let raw = "gyroid failed (status 0): gyroid.grade-range-unsupported: grade endpoint 9/10 is outside the \
                   certified range [-1/4, 1/4]";
        assert_eq!(
            for_user(raw),
            "The grade endpoint 9/10 is outside the supported range [-1/4, 1/4]. Choose an endpoint inside it."
        );
    }

    /// Kernel text with proof wording that no plainer words cover never reaches the screen.
    #[test]
    fn proof_wording_from_the_kernel_is_never_shown() {
        for raw in ["the offset surface is not proved disjoint", "no certified bound for this face", "unverified trim"]
        {
            assert_eq!(for_user(raw), super::UNAVAILABLE, "{raw}");
        }
    }

    /// Refusals of an extrusion's start or limit face read as plain reasons, never as the
    /// generic line or a code.
    #[test]
    fn face_limit_refusals_give_their_reason() {
        for (code, says) in [
            ("features.limit-missed: the selected start face does not cover the profile", "Keep the sketch inside"),
            ("features.limit-parallel: direction lies in the limiting plane", "never reaches it"),
            ("Catallax refused features.unsupported-curved-limit: torus start", "pick a flat face"),
            ("kernel: features.unsupported-limit-surface: curved wall", "pick a flat face"),
            (
                "union failed: intersect.unsupported-pair: Bezier extrusion spline with Bezier extrusion spline; \
                 along the start face",
                "For a boss, turn Merge result off",
            ),
            (
                "cut failed: intersect.bezier-plane-oblique: step op_61; along the start face",
                "For a cut, pick another face",
            ),
            (
                "union failed in the kernel (status 0): intersect.unsupported-pair: Bezier extrusion spline with \
                 cylinder; along the limit face",
                "For a boss, turn Merge result off",
            ),
            (
                "union failed in the kernel (status 0): numbers.operation-budget: rational atlas with rational \
                 atlas; along the limit face",
                "For a boss, turn Merge result off",
            ),
        ] {
            let plain = for_user(code);
            assert!(plain.contains(says), "{code} reads {plain}");
            assert!(!plain.contains("features.") && !plain.contains("Catallax"), "{plain}");
        }
    }

    /// The real-use pass read "Catallax drafts planar faces ..." under the Draft editor and
    /// "... through the kernel" under a drawing view. Hints, labels, tooltips and buttons
    /// written in the source name no kernel, stage or development phase.
    #[test]
    fn interface_texts_name_no_kernel_stage_or_phase() {
        const CALLS: [&str; 7] = [
            "hint(ui, \"",
            "ui.label(\"",
            ".on_hover_text(\"",
            ".on_disabled_hover_text(\"",
            ".hint_text(\"",
            "Button::new(\"",
            "RichText::new(\"",
        ];
        let mut found = Vec::new();
        let mut dirs = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for call in CALLS {
                    for (at, _) in text.match_indices(call) {
                        let rest = &text[at + call.len()..];
                        let literal = &rest[..rest.find('"').unwrap_or(rest.len())];
                        let lower = literal.to_lowercase();
                        let phase = ["stage ", "phase "].iter().any(|w| {
                            lower
                                .match_indices(w)
                                .any(|(i, _)| lower[i + w.len()..].starts_with(|c: char| c.is_ascii_digit()))
                        });
                        if lower.contains("catallax") || lower.contains("kernel") || phase {
                            found.push(format!("{}: {literal}", path.display()));
                        }
                    }
                }
            }
        }
        assert!(found.is_empty(), "{found:#?}");
    }

    #[test]
    fn radius_refusal_keeps_the_proved_limit_and_strict_advice() {
        assert_eq!(
            for_user("fillet.radius-too-large: contact limit; radius limit 1 mm"),
            "The radius is too large for this edge. Try a radius under 1 mm."
        );
        for limit in ["NaN", "inf", "-1", "0", "no limit"] {
            let shown = for_user(&format!("fillet.radius-too-large: contact limit; radius limit {limit} mm"));
            assert_eq!(shown, "The radius is too large for this edge. Try a smaller radius.");
        }
        assert_eq!(
            for_user("fillet.unsupported-corner: equal crossing pole"),
            "Fillets meeting at this corner are not supported yet."
        );
        assert_eq!(
            for_user("export_step failed: numbers.operation-budget: operation work allowance exhausted"),
            "This operation reached its calculation limit. Try a simpler shape or suppress a feature."
        );
        assert_eq!(
            for_user("Cut-Extrude2: edit.work-stopgap: the edit did not finish within 1,000,000,000 work units"),
            "This change took too long to build and was stopped. Try a simpler change."
        );
    }

    /// A fillet that would run into other faces names them as the tree does, with the
    /// largest radius that fits when the kernel found one, and never a code.
    #[test]
    fn a_fillet_that_reaches_other_faces_names_them_and_the_radius_that_fits() {
        let refusal = "fillet failed in the kernel: fillet.radius-too-large: step op_9: the ball reaches a face; \
                       radius limit 3.999 mm";
        assert_eq!(
            for_user(&format!("{refusal}{}Boss-Extrude1 · Side of line 2", soliddraft_model::RUNS_INTO)),
            "This fillet runs into Boss-Extrude1 · Side of line 2. Try a radius under 3.999 mm."
        );
        assert_eq!(
            for_user(&format!(
                "fillet failed in the kernel: fillet.unsupported-overflow: a face{}Cut-Extrude1 · Floor and \
                 Boss-Extrude1 · End cap",
                soliddraft_model::RUNS_INTO
            )),
            "This fillet runs into Cut-Extrude1 · Floor and Boss-Extrude1 · End cap. Reduce the radius or round fewer \
             edges."
        );
        // A ball too large to touch both faces of the edge at once names those faces.
        assert_eq!(
            for_user(&format!(
                "{refusal}{}Boss-Extrude1 · Side of arc 1 and Cut-Extrude1 · Side of line 1",
                soliddraft_model::FITS_BETWEEN
            )),
            "A fillet this size does not fit between Boss-Extrude1 · Side of arc 1 and Cut-Extrude1 · Side of line \
             1. Try a radius under 3.999 mm."
        );
        // Of two stated limits, the smaller one fits both constructions.
        assert_eq!(
            for_user(
                "fillet.radius-too-large: exact path refused fillet.radius-too-large: a; radius limit 5 mm; numerical \
                 continuation refused fillet.radius-too-large: b; radius limit 4.5 mm"
            ),
            "The radius is too large for this edge. Try a radius under 4.5 mm."
        );
    }

    #[test]
    fn a_radius_correction_needs_a_positive_limit_below_the_request() {
        let reason = |limit| format!("fillet.radius-too-large: a face; radius limit {limit} mm");
        assert_eq!(suggested_fillet_radius(&reason("4"), 5.0), Some(3.99));
        assert_eq!(suggested_fillet_radius(&reason("0.005"), 5.0), Some(0.0025));
        for limit in ["5", "NaN", "0", "-1"] {
            assert_eq!(suggested_fillet_radius(&reason(limit), 5.0), None, "{limit}");
        }
        assert_eq!(suggested_fillet_radius("numbers.operation-budget: work allowance exhausted", 5.0), None);
    }

    /// When the exact construction and the general one both refuse, the user reads the
    /// general one's reason: the exact one's may only say it has no construction.
    #[test]
    fn the_general_fillet_construction_gives_the_reason() {
        let both = "fillet failed in the kernel (status 0): features.numerical-fillet-network: step op_96: \
                    features.numerical-fillet-network: exact path refused fillet.unsupported-overflow: a non-end \
                    neighbour intersects the blend carrier; numerical continuation refused \
                    features.numerical-fillet-network: the retained spline assembly needs one outer-boundary edge";
        assert_eq!(for_user(both), "Rounding these edges together is not supported yet. Select different edges.");
        let atlas = "fillet failed in the kernel (status 0): shapes.rational-atlas-unproven: step op_96: \
                     shapes.rational-atlas-unproven: exact path refused fillet.unsupported-topology: a curved \
                     intersection fillet needs one closed ring; numerical continuation refused \
                     shapes.rational-atlas-unproven: the complete regular chart cover could not be proved";
        assert_eq!(
            for_user(atlas),
            "The fillet surface could not be fitted along these edges. Try a different radius or select different \
             edges."
        );
        // The general construction could not take the body in, so it said nothing of the
        // fillet: the exact construction's reason is the one shown.
        let unembedded = "fillet failed in the kernel (status 0): fillet.unsupported-end: step op_9: \
                          fillet.unsupported-end: an arc strip ends at a meridian only on an end plane through its \
                          ring axis; numerical continuation refused features.numerical-embedding-fit: a traced edge \
                          has no fitted curve";
        assert_eq!(for_user(unembedded), "Fillets ending here are not supported yet.");
        // A general reason these words do not know yet still shows no code.
        let unknown = "fillet failed in the kernel (status 0): exact path refused fillet.unsupported-topology: x; \
                       numerical continuation refused vertex.new-reason: y";
        assert_eq!(for_user(unknown), super::GENERIC_FILLET);
        for code in ["features.numerical-fillet-source", "fillet.numerical-body", "features.numerical-fillet-name"] {
            let shown = for_user(&format!("fillet failed in the kernel (status 0): {code}: detail"));
            assert_eq!(
                shown,
                "This fillet cannot be made on the selected edges. Reduce the radius or select different edges."
            );
        }
    }

    /// A fillet the kernel cannot trim against its neighbours says so, rather than the
    /// generic text every other kernel failure gets.
    #[test]
    fn an_intersection_refusal_inside_a_fillet_names_the_trim() {
        let trim = "The fillet could not be trimmed where it meets the faces around it. Try a different radius or \
                    select different edges.";
        for diagnostic in [
            "fillet failed in the kernel (status 0): intersect.unsupported-pair: step 3: intersect.unsupported-pair: \
             surface pair is outside piece 4 coverage",
            "fillet failed in the kernel (status 0): intersect.fillet-cut-plane: step 2: intersect.fillet-cut-plane: \
             the cut does not meet its plane",
        ] {
            assert_eq!(for_user(diagnostic), trim, "{diagnostic}");
        }
        assert_eq!(
            for_user("chamfer failed in the kernel (status 0): intersect.unsupported-pair: no coverage"),
            super::UNAVAILABLE
        );
    }

    /// Only the overflow refusal that finds another face says the fillet reaches one.
    #[test]
    fn overflow_says_another_face_only_when_one_is_reached() {
        let at = |detail: &str| {
            for_user(&format!(
                "fillet failed in the kernel (status 0): fillet.unsupported-overflow: step 2: \
                 fillet.unsupported-overflow: {detail}"
            ))
        };
        for reached in [
            "variable contact region reaches a neighbouring face and needs continuation",
            // A fillet along a plate edge whose radius cuts into a hole beside it.
            "a non-end neighbour intersects the blend carrier; its trimmed contact continuation must be resolved \
             before publishing; maximum unknown",
            "a non-incident face meets the corner's support; its trimmed continuation must be resolved before publishing",
        ] {
            assert_eq!(at(reached), "This fillet reaches another face. Reduce the radius or round fewer edges.");
        }
        for crossing in [
            "nonincident blend carriers meet and require simultaneous contact-region trimming",
            "two blend bands are not proved apart and need trimmed continuation",
            "a junction's separation from another blend is unproved",
        ] {
            assert_eq!(at(crossing), "The rounded edges run into each other. Reduce the radius or round fewer edges.");
        }
        for unproved in [
            "a face reaches the hull of the blend band and needs trimmed continuation",
            "a non-incident face is not proved clear of the corner sphere",
            "a crossing band is not proved clear of another input support",
            "a void inside the inscribed shell needs its blend region trimmed against it",
        ] {
            assert_eq!(at(unproved), "This fillet may run into another face. Reduce the radius or round fewer edges.");
        }
        for nothing_reached in [
            "a contact rail leaves its end-wall edge and needs neighbour continuation",
            "the deeper strip at a vertex runs past the unselected edge and needs neighbour continuation",
            "an offset junction endpoint is not strictly inside its selected run",
            "a crossing contact leaves its input face",
            "a contact rail passes the round's rail outside its edge and needs neighbour continuation",
            "rail contact is not a circle",
        ] {
            let shown = at(nothing_reached);
            assert!(!shown.contains("another face"), "{nothing_reached}: {shown}");
            assert_eq!(
                shown,
                "This fillet would have to continue past the faces beside its edge, which is not supported yet. \
                 Reduce the radius or select different edges."
            );
        }
    }

    #[test]
    fn refusals_explain_the_next_action_without_internal_names() {
        for code in [
            "fillet.radius-too-large",
            "fillet.unsupported-end",
            "fillet.unsupported-corner",
            "fillet.contact-off-face",
            "fillet.unsupported-contact",
            "fillet.unsupported-overflow",
            "fillet.unsupported-topology",
            "recipe.ambiguous-reference",
            "mesh.precision-or-budget",
            "approximate_display failed (status 0): step.numerical-rounding-topology",
            "measure.unsupported-surface",
            "measure.unsupported-pair",
            "measure.nonplanar-face",
            "measure.unsupported-curve",
            "iges.uncertified-model",
            "distance.unsupported-envelope",
            "export_step: unsupported surface",
            "step.unsupported-geometry",
            "numbers.geometric-gap-unproven",
            "mass_properties failed",
            "numbers.operation-budget",
            "kernel unavailable",
            "intersect.unsupported-pair",
            "fillet failed in the kernel: unsupported surface",
        ] {
            assert!(!for_user(code).contains(code));
            let diagnostic = format!("{code}: refused (Catallax stage 3)");
            let shown = for_user(&diagnostic);
            assert!(!shown.contains(code) && !shown.contains("Catallax") && !shown.contains("stage"));
            assert!(!shown.is_empty());
        }
        assert_eq!(for_user("The radius must be more than 0 mm"), "The radius must be more than 0 mm");
        // Texts the real-use pass saw in the Measure panel and the status bar.
        for (seen, says) in [
            (
                "Hole1 · Hole 1 wall and Hole2 · Hole 1 wall could not be measured: parallel_face_to_face failed \
             (status 0): measure.nonplanar-face: face #94 is not planar",
                "cannot be measured",
            ),
            (
                "Fillet1 · Edge 1 and Boss-Extrude2 · End cap could not be measured: unsupported: \
             measure.unsupported-pair: minimum_distance is not supported between Edge(EdgeId(29)) and Face(FaceId(15))",
                "cannot be measured",
            ),
            (
                "Export: export_iges failed (status 0): iges.uncertified-model: the model lacks the \
             exact-definition correspondence the writer needs",
                "export it as STEP",
            ),
        ] {
            assert!(for_user(seen).contains(says), "{seen}: {}", for_user(seen));
        }
        // A code or an id no words cover yet still reads as a refusal.
        for raw in ["face#1674 cannot be named uniquely: two pieces", "loft: boolean.new-reason", "edge#9 is lost"] {
            assert_eq!(for_user(raw), super::UNAVAILABLE, "{raw}");
        }
        // The user's own names are left alone.
        for own in ["Opened base-plate.step", "Saved print.v2-final", "Part #12 was moved", "step_plate: saved"] {
            assert_eq!(for_user(own), own);
        }
        // A feature after an approximate body says why.
        let after = format!("Fillet2: {}", soliddraft_kernel_api::AFTER_APPROXIMATE_BODY);
        assert_eq!(for_user(&after), soliddraft_kernel_api::AFTER_APPROXIMATE_BODY);
        let file = "cannot read /parts/measure.step: No such file or directory (os error 2)";
        assert_eq!(for_user(file), file);
    }
}
