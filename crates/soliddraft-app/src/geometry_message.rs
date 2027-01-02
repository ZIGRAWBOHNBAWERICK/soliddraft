//! Geometry refusals in the interface. Diagnostics retain the original reason.

use soliddraft_kernel_api::cannot;
use soliddraft_model::builds_at;

/// What the user reads for a kernel or backend `message`: plain words, never a code or an
/// id, and never proof wording such as "certified" or "proved", which kernel text can carry.
/// Every message on screen goes through here, so a reason nobody has worded yet still reads as
/// one.
///
/// The kernel's own reason decides the words. A reason these words do not know gives only what
/// could not be done, and no cause: a cause the kernel did not give may be wrong. A message that
/// something was done is not a refusal and does not come here.
pub fn for_user(message: &str) -> String {
    let plain = translate(message);
    let own = unquoted(&plain);
    let raw = says_internals(&own) || shows_code(&own) || names_kernel(&own) || own.contains(" failed (status ");
    if raw { undone(message) } else { plain }
}

/// The words for a refusal of the part, the kernel or a library, where it becomes a tool's
/// answer or the command line's: call it on that error as it is, never on a finished message,
/// which may hold what a script or a person wrote. A refusal that opens by naming what could
/// not be measured keeps that opening, so whoever asked knows which of the things it named is
/// meant.
pub fn refusal(why: impl std::fmt::Display) -> String {
    let message = why.to_string();
    let message = message.as_str();
    if let Some((head, why)) = message.split_once(" could not be measured: ")
        && for_user(why) != why
    {
        let head = format!("{head} could not be measured");
        return match for_user(why) {
            words if words == UNAVAILABLE => format!("{head}, so pick other faces, edges or points."),
            words => format!("{head}. {words}"),
        };
    }
    for_user(message)
}

/// [`refusal`] for a drawing's: a view's name stays in front of the reason.
pub fn drawing_refusal(error: soliddraft_drawing::DrawingError) -> String {
    match error {
        soliddraft_drawing::DrawingError::ViewRefused { view, source } => format!("{view}: {}", refusal(source)),
        other => refusal(other),
    }
}

/// What a shape too finely curved to display reads as.
const DISPLAY_REFUSED: &str =
    "The curved faces of this shape could not be displayed within 0.01 mm, so try a simpler shape.";

/// Whether `answer`, a tool's words for a refusal, says the display was refused.
pub(crate) fn refused_display(answer: &str) -> bool {
    answer.contains(DISPLAY_REFUSED)
}

/// The line for a refusal that names neither a known reason nor what was being done.
const UNAVAILABLE: &str = "This could not be done with this shape, so try another size or a simpler shape.";

/// What could not be done, by the operations and the queries a refusal names in front of
/// "failed", and what to try. None gives a cause.
const UNDONE: [(&[&str], &str, &str); 25] = [
    (&["fillet"], "This fillet cannot be made on the selected edges", "reduce the radius or select different edges"),
    (&["chamfer"], "This chamfer cannot be made on the selected edges", "try smaller setbacks or different edges"),
    (
        &["extrude", "extrude_to", "extrude_from"],
        "This extrusion could not be built",
        "try another depth or a simpler outline",
    ),
    (&["revolve"], "This revolve could not be built", "try another angle or a simpler outline"),
    (&["sweep"], "This sweep could not be built", "try a simpler profile or path"),
    (&["loft"], "This loft could not be built", "try simpler profiles or change their order"),
    (&["shell"], "This body cannot be hollowed", "try a thinner wall or open other faces"),
    (&["hole"], "This hole could not be made", "try another size or place"),
    (&["pattern"], "This pattern could not be built", "try fewer copies or another spacing"),
    (&["mirror"], "This mirror could not be built", "try another plane"),
    (&["draft"], "This draft could not be made", "try a smaller angle or other faces"),
    (&["union"], "These shapes could not be joined", "try another size or place"),
    (&["subtract", "cut"], "This shape could not be cut away", "try another size or place"),
    (&["intersect"], "The part these shapes share could not be built", "try another size or place"),
    (
        &["mass_properties"],
        "The mass properties of this body could not be calculated",
        "try turning off its last feature",
    ),
    (&["edge_length"], "The length of this edge could not be measured", "pick another edge"),
    (&["face_area"], "The area of this face could not be measured", "pick another face"),
    (&["edge_midpoint"], "The middle of this edge could not be found", "pick another edge or its ends"),
    (&["edge_pair", "measure_pair"], NOT_TOGETHER, "pick other faces, edges or points"),
    (
        &["tessellate", "display_result", "approximate_display", "preview_edges", "topology"],
        "This shape could not be displayed",
        "try suppressing a feature",
    ),
    (&["view_curves", "assembly_view", "section_view"], "This view could not be drawn", "try another direction"),
    (&["export_step"], "This shape could not be written as STEP", "export STL or try a simpler shape"),
    (&["export_iges"], "This part could not be written as IGES", "export it as STEP"),
    (&["import_step"], "This file could not be read", "export it again from the program that made it"),
    (&["print_mesh", "print_faces"], "This part could not be prepared for printing", "try suppressing a feature"),
];

/// What two picked things without a measurement between them say.
const NOT_TOGETHER: &str = "These two cannot be measured together";

/// The sentence for a refusal whose reason has no words: what was being done, from the first
/// operation `message` names.
fn undone(message: &str) -> String {
    let named = |name: &str| {
        message.match_indices(name).find_map(|(at, _)| {
            let starts = !message[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
            (starts && message[at + name.len()..].starts_with(" failed")).then_some(at)
        })
    };
    let first = UNDONE
        .iter()
        .filter_map(|(names, what, instead)| Some((names.iter().filter_map(|name| named(name)).min()?, what, instead)))
        .min_by_key(|(at, ..)| *at);
    first.map_or_else(|| UNAVAILABLE.into(), |(_, what, instead)| cannot(what, instead))
}

/// Whether `text` names the kernel itself. A file name that holds the word does not.
fn names_kernel(text: &str) -> bool {
    text.split_whitespace().any(|word| {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        ["kernel", "Kernel", "Catallax", "Catallax's"].contains(&word)
    })
}

/// Whether `text` shows a kernel code such as `boolean.classify-ambiguous` or an entity id such
/// as `face#1674`. A file name such as `top-plate.step` is neither.
fn shows_code(text: &str) -> bool {
    text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ':' | ';' | '"')).any(|word| {
        let word = word.trim_end_matches('.');
        word.split_once('#').is_some_and(|(kind, number)| {
            ["face", "edge", "vertex", "body"].contains(&kind) && number.bytes().all(|b| b.is_ascii_digit())
        })
    }) || KERNEL_FAMILIES.iter().any(|family| has_code(text, family))
}

/// The first words of the kernel's codes.
const KERNEL_FAMILIES: [&str; 33] = [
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
    "tolerant",
    "topology",
];

/// `text` without its file names, in lower case. A file is named as its owner chose, so its
/// name is not wording.
fn wording(text: &str) -> String {
    let named = |word: &&str| !word.trim_end_matches(['.', ':', ',', ';']).contains(['.', '/', '\\']);
    text.split_whitespace().filter(named).collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Whether `text` uses proof, check or certification wording, or calls something unsupported.
/// Whole words only: a waterproof seal is not a proof.
fn says_internals(text: &str) -> bool {
    let text = wording(text);
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    // With a space round every word, so each pattern below is of whole words or their start.
    let words = format!(" {} ", words.join(" "));
    words.contains(" certif")
        || words.contains(" uncertif")
        || words.contains(" proof ")
        || words.contains(" proofs ")
        || words.contains(" proved ")
        || words.contains(" proven ")
        || words.contains(" unproved ")
        || words.contains(" unproven ")
        || words.contains(" verified ")
        || words.contains(" unverified ")
        || words.contains(" unsupported ")
        || words.contains(" not checked ")
}

/// `text` without what it quotes: a name a person chose is not the app's wording.
fn unquoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['`', '"']) {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let quote = &from[..1];
        match from[1..].split_once(quote) {
            Some((_, after)) => rest = after,
            None => {
                rest = &from[1..];
            }
        }
    }
    out.push_str(rest);
    out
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
        return match builds_at(message) {
            Some(radius) => format!("A fillet this size does not fit between {faces}. Try a radius of {radius} mm."),
            None => format!("A fillet this size does not fit between {faces}. Try a smaller radius."),
        };
    }
    if let Some((message, at)) = message.split_once(soliddraft_model::BLENDS_MEET) {
        let which = |kind: &str| match at.trim().strip_prefix("at ") {
            Some(faces) => format!("The {kind} at {faces} meet each other."),
            None => format!("These {kind} meet each other."),
        };
        if message.contains("chamfer") {
            let which = which("chamfers");
            return match builds_at(message) {
                Some(size) => format!("{which} Try setbacks of {size} mm."),
                None => format!("{which} Try smaller setbacks."),
            };
        }
        let which = which("fillets");
        return match builds_at(message) {
            Some(radius) => format!("{which} Try a radius of {radius} mm."),
            None => format!("{which} Reduce the radius or round fewer edges."),
        };
    }
    let (message, reaches) = match message.split_once(soliddraft_model::RUNS_INTO) {
        Some((message, faces)) => (message, Some(faces.trim())),
        None => (message, None),
    };
    if let Some(reaches) = reaches.filter(|faces| !faces.is_empty()) {
        if message.contains("chamfer") {
            return match builds_at(message) {
                Some(size) => format!("This chamfer runs into {reaches}. Try setbacks of {size} mm."),
                None => format!("This chamfer runs into {reaches}. Try smaller setbacks."),
            };
        }
        return match builds_at(message) {
            Some(radius) => format!("This fillet runs into {reaches}. Try a radius of {radius} mm."),
            None => format!("This fillet runs into {reaches}. Reduce the radius or round fewer edges."),
        };
    }
    if message.contains("fillet.radius-too-large") {
        return match builds_at(message) {
            Some(radius) => format!("The radius is too large for this edge. Try a radius of {radius} mm."),
            None => "The radius is too large for this edge. Try a smaller radius.".into(),
        };
    }
    if has_code(message, "chamfer") {
        if message.contains("distances stay below ") {
            return "This chamfer is too wide at the corner. Try smaller setbacks.".into();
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
        let general = general.trim_start_matches([':', ' ']);
        let fillet = |why: &str| {
            known(&format!("fillet failed: {why}"))
                .or_else(|| {
                    let code =
                        message.contains("fillet.setback-too-short") || message.contains("fillet.setback-too-long");
                    code.then(|| known(message)).flatten()
                })
                .unwrap_or_else(|| GENERIC_FILLET.into())
        };
        // Unless the general one could not take the body in at all: then it said nothing
        // of the fillet, and the exact construction's reason is the one there is.
        if general.starts_with("features.numerical-embedding") {
            return fillet(exact);
        }
        // A reason these words do not cover yet still never shows its code.
        return fillet(general);
    }
    known(message).unwrap_or_else(|| message.to_owned())
}

/// What stops the move of a flat face, and how far it can go, as the kernel worked it out.
fn stopped_move(message: &str) -> Option<String> {
    let (_, why) = message.split_once("direct.move-face")?;
    let (_, why) = why.split_once("the face cannot move")?;
    let why = why.split('"').next().unwrap_or(why).trim_end();
    let mut sentences = why.split("; ").map(|part| {
        let mut letters = part.chars();
        letters.next().map_or_else(String::new, |first| format!("{}{}.", first.to_uppercase(), letters.as_str()))
    });
    let first = sentences.next()?;
    let rest: Vec<String> = sentences.collect();
    Some([format!("The face cannot move{first}"), rest.join(" ")].join(" ").trim_end().to_owned())
}

/// Why a face edit on an imported solid did not heal, in the user's terms.
fn direct_face(message: &str) -> &'static str {
    let says = |codes: &[&str]| codes.iter().any(|code| message.contains(code));
    if says(&["a turn requires a planar support"]) {
        "Only a flat face can be turned, so pick a flat face."
    } else if says(&["replacement preserves"]) {
        "A face can only take the place of one of its own kind, so pick a flat face for a flat one or a round face \
         for a round one."
    } else if says(&["direct.support-family"]) {
        "Only a flat or a round face can be moved or offset, so pick one of those."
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
    } else if says(&["direct.hole-wall"]) {
        "Pick a wall of the hole to remove it."
    } else if says(&["direct.hole-mouth"]) {
        "Only a whole hole can be removed, so pick a wall of one that is closed all round."
    } else if says(&["direct.fillet-family"]) {
        "Pick a round face to remove its round."
    } else if says(&["direct.fillet-tangency", "direct.fillet-end"]) {
        "This round cannot be changed together with the faces beside it, so pick another one."
    } else if says(&["direct.body-kind", "direct.not-solid"]) {
        "The faces of this body cannot be edited, so change them in the program that made it and import it again."
    } else if says(&["three- or four-sided"]) {
        "Only a face with three or four sides can be removed, so pick another face."
    } else if says(&["direct.four-sided"]) {
        "Only a face with four separate sides can be removed, so pick another face."
    } else if says(&[
        "direct.neighbourhood",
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
    "This fillet cannot be made on the selected edges, so reduce the radius or select different edges.";

/// What a refusal says before the general fillet construction's own reason.
const NUMERICAL_REFUSED: &str = "numerical continuation refused";

/// The radius to offer when a fillet is refused: one that was built on the same edges.
pub(crate) fn suggested_fillet_radius(message: &str, requested: f64) -> Option<f64> {
    builds_at(message).filter(|radius| *radius < requested)
}

/// The words for a reason the kernel gives, or `None` where these words do not know it.
fn known(message: &str) -> Option<String> {
    let says = |codes: &[&str]| codes.iter().any(|code| message.contains(code));
    // Some codes come from a fillet and from other operations alike.
    let fillet = message.contains("fillet");
    if let Some(why) = stopped_move(message) {
        return Some(why);
    }
    let own = if says(&[
        "field.print-unresolved",
        "field.print-budget",
        "field.print-grid",
        "field.print-vertices",
        "print.brep-accuracy",
        "print.brep-encoding-topology",
    ]) {
        "The requested accuracy could not be reached within the calculation limits, so ask for a coarser accuracy."
    } else if says(&["print.brep-topology", "field.print-topology"]) {
        "SolidDraft could not build a closed, sound print surface from this part, so try another size."
    } else if says(&["field.print-disconnected"]) {
        "The print output has disconnected pieces, so edit the part before exporting."
    } else if says(&["distance.planar-domain", "field.recipe: recipe.wrong-role"]) {
        // The second is a lattice or gyroid on an imported body with features added: their
        // steps name faces of the import that the field cannot rebuild.
        return Some(cannot(
            "A shape with curved faces, or an import with features added, cannot be filled this way",
            "use a shape with flat faces only",
        ));
    } else if says(&["This operation needs a shape known exactly"]) {
        "This operation needs a shape known exactly, and this one is known only within a tolerance, so use another shape."
    } else if says(&[soliddraft_kernel_api::AFTER_APPROXIMATE_BODY]) {
        soliddraft_kernel_api::AFTER_APPROXIMATE_BODY
    } else if says(&["import.not-solid"]) && (says(&["lattice failed"]) || says(&["gyroid failed"])) {
        return Some(cannot(
            "A lattice or gyroid cannot fill this imported shape because an edge does not meet its curve exactly",
            "try a body built in SolidDraft or change the import",
        ));
    } else if says(&[
        "field.import-domain",
        "field.import-unsupported",
        "field.import-source",
        "field.import-spline",
        "field.import-missing-source",
    ]) {
        "A lattice or gyroid needs a solid body it can rebuild, and this imported shape cannot be used, so try a body built in SolidDraft or change the import."
    } else if says(&[soliddraft_model::AT_LIMIT_FACE, soliddraft_model::AT_START_FACE]) {
        // The sweep reached the face; only joining it to the body there, or cutting it away,
        // failed.
        "The shape could not be joined or cut along this face. For a boss, turn Merge result off so the new solid is \
         a body of its own. For a cut, pick another face."
    } else if says(&["boolean.self-touching-shell"]) {
        "The part would touch itself there, with no thickness in between. Move it or change its size."
    } else if says(&["direct_face failed"]) {
        direct_face(message)
    } else if says(&["kernel unavailable"]) && !shows_code(message) {
        // A refusal can come as "unavailable" too, such as a used-up work allowance. Its
        // own code then says what happened.
        "SolidDraft can no longer build shapes, so save your work and start it again."
    } else if says(&["(SD-DISPLAY-"]) {
        DISPLAY_REFUSED
    } else if says(&["fillet.unsupported-end"]) {
        "The fillet cannot end where these edges end, so select different edges."
    } else if says(&["fillet.setback-too-short"]) {
        "The setback must be greater than the fillet radius."
    } else if says(&["fillet.setback-too-long"]) {
        "The setback does not fit on the selected edges. Use a smaller setback, or shorten it on short edges."
    } else if says(&["fillet.unsupported-corner"]) {
        "The fillets cannot meet at this corner, so round fewer edges."
    } else if says(&["fillet.contact-off-face"]) {
        "The fillet would leave the selected faces. Reduce the radius or choose different edges."
    } else if says(&["fillet.unsupported-overflow"]) {
        overflow(message)
    } else if says(&["fillet.unsupported-contact"]) {
        "This edge and radius cannot be rounded together. Try a smaller radius or a different edge."
    } else if says(&["fillet.unsupported-topology"]) {
        "This selection does not define a supported sharp edge. Choose a different edge."
    } else if says(&[
        "features.numerical-fillet-network",
        "features.numerical-fillet-closure",
        "fillet.numerical-chain",
    ]) {
        "The selected edges could not be rounded, so select different edges."
    } else if says(&["fillet.numerical-contact"]) {
        "The fillet cannot roll along this edge at this radius. Try a different radius or select different edges."
    } else if says(&["fillet.fitting"]) || fillet && says(&["shapes.rational-atlas"]) {
        "The fillet surface could not be fitted along these edges. Try a different radius or select different edges."
    } else if says(&["recipe.ambiguous-reference"]) {
        "This selection matches more than one edge or face. Pick the intended edge or face again."
    } else if says(&["the tilted wall leaves the face that it goes on into"]) {
        "The face beside this one runs on smoothly from it, so tilting this face alone would pull them apart. Tilt both faces, or draft before rounding."
    } else if says(&["draft.parallel-face-normal"]) {
        "Draft cannot tilt a face that lies across the pull. Pick side faces."
    } else if has_code(message, "draft") {
        "Draft cannot tilt these faces, so try other faces or draft before the cuts."
    } else if says(&["mesh.precision-or-budget"]) {
        "This shape could not be displayed, so try suppressing a feature."
    } else if says(&["approximate_display"]) {
        // Catallax built an approximate body but could not sample its surfaces.
        "The approximate surfaces of this shape could not be displayed. Try a different size or select \
         different edges."
    } else if says(&["edit.work-stopgap"]) {
        "This change took too long to build and was stopped. Try a simpler change."
    } else if says(&["numbers.operation-budget"]) && says(&["export_iges failed"]) {
        // An export that ran out names the format asked for and one to try.
        "IGES export reached its calculation limit, so export the part as STEP."
    } else if says(&["numbers.operation-budget"]) && says(&["export_step failed"]) {
        "STEP export reached its calculation limit, so export STL or try a simpler shape."
    } else if says(&["numbers.operation-budget"]) {
        "This operation reached its calculation limit. Try a simpler shape or suppress a feature."
    } else if says(&["measure.unsupported-pair", "measure.angle-domain"]) {
        return Some(cannot(NOT_TOGETHER, "pick other faces, edges or points"));
    } else if says(&["measure.unsupported-curve"]) {
        return Some(cannot("This edge has no single middle", "pick a straight edge or its ends"));
    } else if says(&["measure.no-shape"]) {
        return Some(cannot("There is nothing to measure here", "pick another face, edge or corner"));
    } else if says(&["iges.uncertified-model"]) {
        "This part cannot be written as IGES, so export it as STEP."
    } else if says(&["step.unsupported-geometry"]) {
        "This shape cannot be written as STEP, so export STL or try a simpler shape."
    } else if says(&["fillet failed"]) && has_code(message, "intersect") {
        // The kernel could not cut the rounded face where it meets the faces around it.
        "The fillet could not be trimmed where it meets the faces around it. Try a different radius or select \
         different edges."
    } else if has_code(message, "fillet") || fillet && says(&["features.numerical-"]) {
        GENERIC_FILLET
    } else if says(&["features.limit-missed"]) {
        "The sketch reaches past the start or limit face along the extrusion. Keep the sketch inside the face, or \
         pick a larger face."
    } else if says(&["features.limit-parallel"]) {
        "The extrusion runs along the limit face and never reaches it. Pick another face."
    } else if says(&["features.unsupported-curved-limit", "features.unsupported-limit-surface"]) {
        "The extrusion cannot start or end on that face, so give it a depth or use up to a face instead."
    } else {
        return None;
    };
    Some(own.to_owned())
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
        "The rounded edges may run into each other. Reduce the radius or round fewer edges."
    } else if says(&["reaches a neighbouring face", "intersects the blend carrier", "meets the corner's support"]) {
        "This fillet reaches another face. Reduce the radius or round fewer edges."
    } else if says(&["not proved clear", "reaches the hull", "trimmed against"]) {
        "This fillet may run into another face. Reduce the radius or round fewer edges."
    } else {
        "This fillet would have to continue past the faces beside its edge. Reduce the radius or select different \
         edges."
    }
}

/// Whether `message` carries a diagnostic code of `family`, such as
/// `measure.nonplanar-face`: the family, a dot and hyphenated lowercase words. A file
/// name such as `measure.step` or `measure.top-view.pdf` is not one.
fn has_code(message: &str, family: &str) -> bool {
    message.match_indices(family).any(|(at, _)| {
        let before = message[..at].chars().next_back();
        let code = message[at + family.len()..].strip_prefix('.').unwrap_or("");
        let end = code.find(|c: char| !c.is_ascii_lowercase() && c != '-').unwrap_or(code.len());
        let (word, after) = code.split_at(end);
        let goes_on = after.strip_prefix('.').is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_alphanumeric()));
        !before.is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '\\'))
            && word.contains('-')
            && !word.starts_with('-')
            && !goes_on
    })
}

#[cfg(test)]
mod tests {
    use super::{for_user, suggested_fillet_radius};

    #[test]
    fn a_face_that_cannot_move_that_far_says_what_stops_it_and_how_far_it_can_go() {
        let message = r#"direct_face failed: Numerical(Refusal { code: "direct.move-face", detail: "the face cannot move in by 9 mm: nothing is left of the part; it can move in by 7.95 mm", bound: None })"#;
        let said = "The face cannot move in by 9 mm: nothing is left of the part. It can move in by 7.95 mm.";
        assert_eq!(for_user(message), said);
    }

    /// A graded field's range refusal keeps its numbers and loses the kernel's proof words.
    #[test]
    fn what_a_person_wrote_is_not_taken_for_the_kernels_words() {
        for kept in [
            "The waterproof seal groove is too shallow.",
            "no feature named `Proof cap` (the tree has: Sketch1, Waterproof cap)",
            "Waterproof cap must come after Sketch1, which it reads",
            "There is no \"unsupported\" face here.",
        ] {
            assert_eq!(for_user(kept), kept);
            assert_eq!(super::refusal(kept), kept);
        }
        for internal in ["the offset is not certified", "unsupported: a curved wall", "extrude failed in the kernel"] {
            assert_ne!(for_user(internal), internal);
        }
    }

    #[test]
    fn a_field_on_an_import_with_features_says_what_it_can_fill() {
        let raw = "lattice failed (status 0): field.recipe: recipe.wrong-role: step op_44 names a imported face of \
                   op_29, which makes none";
        assert!(for_user(raw).contains("use a shape with flat faces only"), "{}", for_user(raw));
    }

    #[test]
    fn a_grade_out_of_range_gives_the_range_in_plain_words() {
        let raw = "gyroid failed (status 0): gyroid.grade-range-unsupported: grade endpoint 9/10 is outside the \
                   certified range [-1/4, 1/4]";
        assert_eq!(
            for_user(raw),
            "The grade endpoint 9/10 is outside the supported range [-1/4, 1/4]. Choose an endpoint inside it."
        );
    }

    /// The kernel's reason decides the words. Where it gives none these words know, the
    /// sentence says what could not be done and no cause.
    #[test]
    fn a_refusal_gives_a_cause_only_where_the_kernel_did() {
        let failed = |what: &str, why: &str| for_user(&format!("{what} failed (status 0): {why}"));
        for (what, why, says) in [
            // Nothing was picked for the properties of a body.
            (
                "mass_properties",
                "measure.unsupported-surface: trimmed rolling band",
                "The mass properties of this body could not be calculated, so try turning off its last feature.",
            ),
            (
                "mass_properties",
                "measure.budget-exhausted: 200000 pieces",
                "The mass properties of this body could not be calculated, so try turning off its last feature.",
            ),
            (
                "face_area",
                "measure.budget-exhausted: x",
                "The area of this face could not be measured, so pick another face.",
            ),
            (
                "edge_pair",
                "measure.irrational-plane: x",
                "These two cannot be measured together, so pick other faces, edges or points.",
            ),
            // The kernel could not decide where two things meet, which says nothing of a gap.
            (
                "tessellate",
                "numbers.geometric-gap-unproven: a torus meridian needs exact finite parameter roots",
                "This shape could not be displayed, so try suppressing a feature.",
            ),
            (
                "extrude",
                "numbers.geometric-gap-unproven: finite spline endpoint order needs an exact sign",
                "This extrusion could not be built, so try another depth or a simpler outline.",
            ),
            // A code fillets share with other operations is not a fillet elsewhere.
            (
                "union",
                "features.numerical-embedding: an edge has no fitted curve",
                "These shapes could not be joined, so try another size or place.",
            ),
            ("lattice", "lattice.new-reason: x", super::UNAVAILABLE),
        ] {
            assert_eq!(failed(what, why), says, "{what}: {why}");
        }
        for (why, says) in [
            ("direct.support-family: a turn requires a planar support", "Only a flat face can be turned"),
            ("direct.support-family: move requires a planar or cylindrical support", "can be moved or offset"),
            ("direct.support-family: offset requires a planar or cylindrical support", "can be moved or offset"),
            ("direct.support-family: replacement preserves the planar or cylindrical support family", "its own kind"),
            ("direct.fillet-tangency: retained side-support tangency exceeds the tolerance", "This round cannot be"),
            ("direct.hole-mouth: no complete exterior hole mouth was found", "Only a whole hole"),
        ] {
            let said = failed("direct_face", why);
            assert!(said.contains(says), "{why}: {said}");
        }
    }

    /// A file's own name is never read as a code, a proof word or the kernel.
    #[test]
    fn a_file_name_is_not_a_reason() {
        for name in ["part-numbers.pdf", "numbers.top-view.pdf", "kernel-housing.step", "proof.step", "draft.step"] {
            let said = format!("cannot read /parts/{name}: No such file or directory (os error 2)");
            assert_eq!(for_user(&said), said);
        }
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
            ("Catallax refused features.unsupported-curved-limit: torus start", "give it a depth or use up to a face"),
            ("kernel: features.unsupported-limit-surface: curved wall", "give it a depth or use up to a face"),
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
    fn blends_of_picked_edges_that_meet_say_so_with_the_size() {
        let refusal = |built: &str| {
            format!("chamfer.unsupported-overflow: a{built}; radius limit 6 mm{}", soliddraft_model::BLENDS_MEET)
        };
        let shown = for_user(&refusal("; builds at 5.99 mm"));
        assert_eq!(shown, "These chamfers meet each other. Try setbacks of 5.99 mm.");
        // A limit alone is no setback to suggest.
        assert_eq!(for_user(&refusal("")), "These chamfers meet each other. Try smaller setbacks.");
        let refusal = format!("fillet.unsupported-overflow: a{}", soliddraft_model::BLENDS_MEET);
        assert_eq!(for_user(&refusal), "These fillets meet each other. Reduce the radius or round fewer edges.");
        let refusal = format!(
            "fillet.unsupported-overflow: a; builds at 4.99 mm; radius limit 5 mm{} at Boss-Extrude1 · Side of line 1 \
             and Hole1 · Wall",
            soliddraft_model::BLENDS_MEET
        );
        assert_eq!(
            for_user(&refusal),
            "The fillets at Boss-Extrude1 · Side of line 1 and Hole1 · Wall meet each other. Try a radius of 4.99 mm."
        );
    }

    #[test]
    fn a_radius_refusal_names_only_a_radius_that_was_built() {
        assert_eq!(
            for_user("fillet.radius-too-large: contact limit; builds at 0.99 mm; radius limit 1 mm"),
            "The radius is too large for this edge. Try a radius of 0.99 mm."
        );
        for limit in ["NaN", "inf", "-1", "0", "no limit"] {
            let shown = for_user(&format!("fillet.radius-too-large: contact limit; radius limit {limit} mm"));
            assert_eq!(shown, "The radius is too large for this edge. Try a smaller radius.");
        }
        assert_eq!(
            for_user("fillet.unsupported-corner: equal crossing pole"),
            "The fillets cannot meet at this corner, so round fewer edges."
        );
        assert_eq!(
            for_user("extrude failed: numbers.operation-budget: operation work allowance exhausted"),
            "This operation reached its calculation limit. Try a simpler shape or suppress a feature."
        );
        // An export that ran out names the format asked for and one that can be tried.
        assert_eq!(
            for_user("export_iges failed (status 0): numbers.operation-budget: operation work allowance exhausted"),
            "IGES export reached its calculation limit, so export the part as STEP."
        );
        assert_eq!(
            for_user("export_step failed (status 0): numbers.operation-budget: operation work allowance exhausted"),
            "STEP export reached its calculation limit, so export STL or try a simpler shape."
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
                       builds at 3.98 mm; radius limit 3.999 mm";
        assert_eq!(
            for_user(&format!("{refusal}{}Boss-Extrude1 · Side of line 2", soliddraft_model::RUNS_INTO)),
            "This fillet runs into Boss-Extrude1 · Side of line 2. Try a radius of 3.98 mm."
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
             1. Try a radius of 3.98 mm."
        );
        // A limit alone is no radius to suggest.
        assert_eq!(
            for_user(
                "fillet.radius-too-large: exact path refused fillet.radius-too-large: a; radius limit 5 mm; numerical \
                 continuation refused fillet.radius-too-large: b; radius limit 4.5 mm"
            ),
            "The radius is too large for this edge. Try a smaller radius."
        );
    }

    #[test]
    fn a_radius_correction_needs_a_smaller_radius_that_was_built() {
        let reason = |radius| format!("fillet.radius-too-large: a face; builds at {radius} mm; radius limit 6 mm");
        assert_eq!(suggested_fillet_radius(&reason("3.99"), 5.0), Some(3.99));
        for radius in ["5", "NaN", "0", "-1"] {
            assert_eq!(suggested_fillet_radius(&reason(radius), 5.0), None, "{radius}");
        }
        assert_eq!(suggested_fillet_radius("fillet.radius-too-large: a face; radius limit 4 mm", 5.0), None);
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
        assert_eq!(for_user(both), "The selected edges could not be rounded, so select different edges.");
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
        assert_eq!(for_user(unembedded), "The fillet cannot end where these edges end, so select different edges.");
        // A general reason these words do not know yet still shows no code.
        let unknown = "fillet failed in the kernel (status 0): exact path refused fillet.unsupported-topology: x; \
                       numerical continuation refused vertex.new-reason: y";
        assert_eq!(for_user(unknown), super::GENERIC_FILLET);
        for code in ["features.numerical-fillet-source", "fillet.numerical-body", "features.numerical-fillet-name"] {
            let shown = for_user(&format!("fillet failed in the kernel (status 0): {code}: detail"));
            assert_eq!(shown, super::GENERIC_FILLET);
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
            "This chamfer cannot be made on the selected edges, so try smaller setbacks or different edges."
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
            assert_eq!(
                at(crossing),
                "The rounded edges may run into each other. Reduce the radius or round fewer edges."
            );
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
                "This fillet would have to continue past the faces beside its edge. Reduce the radius or select \
                 different edges."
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
            "measure.angle-domain",
            "measure.unsupported-curve",
            "measure.no-shape",
            "iges.uncertified-model",
            "distance.unsupported-envelope",
            "export_step failed (status 0): unsupported surface",
            "step.unsupported-geometry",
            "numbers.geometric-gap-unproven",
            "mass_properties failed (status 0)",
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
                "Fillet1 · Edge 1 and Boss-Extrude2 · End cap could not be measured: unsupported: \
             measure.unsupported-pair: minimum_distance is not supported between Edge(EdgeId(29)) and Face(FaceId(15))",
                "cannot be measured",
            ),
            (
                "edge_midpoint failed (status 0): measure.unsupported-curve: edge #29 is not a finite straight edge",
                "no single middle",
            ),
            ("measure.no-shape: the face is not drawn", "nothing to measure here"),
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
