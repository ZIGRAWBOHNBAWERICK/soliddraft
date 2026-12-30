//! A STEP file in place of another: which face of the new file each face of the old one is.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use catallax_import::tolerant::opened::OpenedStep;
use catallax_import::tolerant::{TolerantBody, TolerantFace};
use catallax_import::{Curve, Surface};

use super::*;

/// A face of a file: its body, its key, and all that the file states of it but the names. A face
/// with a surface or an edge of a kind that has no form of its own here has no definition.
struct Stated {
    solid: String,
    face: String,
    definition: Option<String>,
}

fn definition(body: &TolerantBody, face: &TolerantFace) -> Option<String> {
    let dec = Decider::default();
    let surface = match &face.surface {
        Surface::Retained(kept) => kept.plain_surface(&dec)?,
        surface => (surface.clone(), false),
    };
    let mut text = format!("{surface:?} {}", face.same_sense);
    let point = |vertex: usize| &body.vertices()[vertex].source.point;
    for bound in &face.loops {
        write!(text, "\n{} {} {:?}", bound.outer, bound.orientation, bound.vertex.map(point)).ok()?;
        for usage in &bound.edges {
            let edge = &body.edges()[usage.edge];
            let curve = match &edge.curve {
                Curve::Retained(kept) => kept.plain_curve(&dec)?,
                curve => curve.clone(),
            };
            let ends = edge.vertices.map(point);
            write!(text, "\n{curve:?} {} {} {ends:?}", edge.curve_same_sense, usage.forward).ok()?;
        }
    }
    Some(catallax_import::sha256_hex(text.as_bytes()))
}

/// Every face of the file's solids and surfaces, as the file has it and not as opening it left it.
fn stated(opened: &OpenedStep) -> KernelResult<Vec<Stated>> {
    let mut faces = Vec::new();
    for index in tolerant::required_shapes(opened)? {
        let body = &opened.source().bodies()[index];
        let Ok(body) = body.materialize(&mut Decider::default()) else { continue };
        for face in body.shells().iter().flat_map(|shell| &shell.faces) {
            let definition = definition(&body, face);
            faces.push(Stated { solid: body.name().to_owned(), face: face.name.clone(), definition });
        }
    }
    Ok(faces)
}

/// Matches the imports of one STEP file to its replacement by what the two files state of their
/// faces. It asks nothing of the bodies, so one that is not exact is matched like any other.
pub(super) fn replace_step(
    kernel: &CatallaxKernel,
    request: &FileReplacementRequest<'_>,
) -> KernelResult<FileReplacement> {
    let old = stated(&*kernel.opened_step(request.old_source)?)?;
    let new = stated(&*kernel.opened_step(request.new_source)?)?;
    let by_definition = |faces: &[Stated]| {
        let mut found: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (index, face) in faces.iter().enumerate() {
            if let Some(definition) = &face.definition {
                found.entry(definition.clone()).or_default().push(index);
            }
        }
        found
    };
    let (in_old, in_new) = (by_definition(&old), by_definition(&new));
    let partner = |face: &Stated| -> Result<&Stated, &'static str> {
        let definition = face.definition.as_ref().ok_or("its geometry could not be matched")?;
        match (in_old[definition].as_slice(), in_new.get(definition).map(Vec::as_slice)) {
            (_, None) => Err("changed or removed"),
            ([_], Some([index])) => Ok(&new[*index]),
            _ => Err("the same face occurs more than once"),
        }
    };
    // A solid goes on as the one that has faces of it and of no other solid.
    let pairs: BTreeSet<(&str, &str)> =
        old.iter().filter_map(|face| Some((face.solid.as_str(), partner(face).ok()?.solid.as_str()))).collect();
    let same_solid = |solid: &str| {
        let mut found = pairs.iter().filter(|(old, _)| *old == solid);
        let (Some((_, new)), None) = (found.next(), found.next()) else { return None };
        (pairs.iter().filter(|(_, other)| other == new).count() == 1).then(|| (*new).to_owned())
    };
    let (mut imports, mut reasons) = (Vec::new(), Vec::new());
    for selected in request.source_solids {
        let source_solid = selected.as_deref().and_then(same_solid);
        if let (Some(solid), None) = (selected, &source_solid) {
            reasons.push(format!("The new file has no solid with the same faces as solid {solid}."));
        }
        let mut import = ReplacedImport { source_solid, ..Default::default() };
        for face in old.iter().filter(|face| selected.as_ref().is_none_or(|solid| *solid == face.solid)) {
            match partner(face) {
                Ok(new) => drop(import.faces.insert(face.face.clone(), new.face.clone())),
                Err(why) => drop(import.unresolved_faces.insert(face.face.clone(), why.to_owned())),
            }
        }
        imports.push(import);
    }
    if !reasons.is_empty() {
        return Ok(FileReplacement::Unresolved { reasons });
    }
    Ok(FileReplacement::Verified { old_recipe_sha256: request.old_sha256.to_owned(), imports })
}
