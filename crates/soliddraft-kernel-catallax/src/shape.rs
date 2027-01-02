//! Body edits that keep the target's history and any separate tool body.

use std::sync::Arc;

use catallax_numbers::Decider;
use catallax_recipe::{Axis, Number, Operation, Pose, SplitSide};
use catallax_shapes::spline_tools::RationalSplineSurface;
use catallax_topology::numerical::surface::{OFFSET_MAY_FOLD, certified_offset};
use soliddraft_kernel_api::*;

use crate::{CatallaxKernel, RequestPolicy, Solid, Stored, approximate::Approximate, native, sheet::Sheet};

/// A face the kernel cannot tell apart from its neighbours, which came from one face.
fn face_in_pieces() -> KernelError {
    KernelError::cannot("This face is one of several pieces of a cut face", "pick a face that is in one piece")
}

/// What a surface that is not one whole freeform patch says to an offset or an extension.
fn not_a_patch() -> KernelError {
    KernelError::cannot(
        "Only an untrimmed freeform surface with four sides can be offset or extended; a solid body has no surface to extend",
        "pick such a surface",
    )
}

/// Why a surface was not offset or extended, from Catallax's own reason. A reason that does
/// not say what is wrong with the surface or the size gives no cause.
fn sheet_refusal(edit: SheetEdit, refusal: &catallax_numbers::Refusal) -> KernelError {
    match (edit, refusal.code) {
        (edit, "numbers.operation-budget" | "numbers.resource-limit") => sheet_too_long(edit),
        (SheetEdit::Offset(_), OFFSET_MAY_FOLD) => {
            KernelError::cannot("The surface could fold over itself at this offset", "use a smaller distance")
        }
        (SheetEdit::Offset(_), _) => {
            KernelError::cannot("This surface could not be offset", "try a smaller distance or the other side")
        }
        (SheetEdit::Extend { .. }, _) => {
            KernelError::cannot("This surface could not be extended", "try a boundary nearer to its edge")
        }
    }
}

/// A surface edit stopped by its work allowance, which says nothing about the surface.
fn sheet_too_long(edit: SheetEdit) -> KernelError {
    let (what, instead) = match edit {
        SheetEdit::Offset(_) => ("This offset took too long to build and was stopped", "try a smaller distance"),
        SheetEdit::Extend { .. } => {
            ("This extension took too long to build and was stopped", "try a boundary nearer to its edge")
        }
    };
    KernelError::cannot(what, instead)
}

pub(super) fn refusal(code: &str) -> KernelError {
    let reason = match code {
        "deform.bend-axis" => "Move the bend axis outside the body",
        "deform.bend-overlap" => "Use a larger radius so the body bends less than one turn",
        "deform.definition" => "Check the axis, direction and dimensions",
        "deform.fit" => "Try a smaller deformation or a larger radius",
        "boolean.imprint-off-body" | "imprint.no-contact" => "Choose a tool or path that crosses the body's faces",
        "boolean.imprint-open-end" => "The imprint must close or reach the edge of the face",
        "imprint.path-end" => "The path must cross the face or close on itself",
        "boolean.imprint-slit" => "One cut from edge to edge of a closed band leaves it in one piece. Add a second cut",
        "boolean.split-sheet-open" => "The path must sweep a sheet that cuts all the way through the body",
        "boolean.split-sheet-joins" | "features.split-side" => {
            "The sheet leaves one piece on both of its sides. Choose a path that divides the body"
        }
        "tolerant.side" | "tolerant.section" | "tolerant.check" => {
            "The body cannot be cut cleanly there. Move the cut a little or choose another"
        }
        "features.sheet-along-direction" => "A line along the direction sweeps no sheet. Choose another direction",
        "features.sheet-arc-in-plane" => {
            "An arc whose plane holds the direction sweeps no sheet. Choose another direction"
        }
        "shapes.rational-atlas-unproven" => {
            return KernelError::cannot("A curved face of this body cannot take this edit", "try another body");
        }
        _ => return KernelError::cannot("This edit cannot be made on this body", "try smaller values or another body"),
    };
    KernelError::InvalidInput(reason.into())
}

pub(super) fn wrap_refusal(code: &str) -> KernelError {
    let reason = match code {
        "wrap.face" => "Pick a flat face, or a whole round face between two circular edges",
        "wrap.face-shape" => "Pick a whole round face between two circular edges",
        "wrap.sketch-plane" => "Sketch on a plane parallel to the flat face, or to the round face's axis",
        "wrap.height" => "The wrap reaches the round face's axis. Choose a smaller height",
        "wrap.overlap" => "The sketch reaches all the way round. Make it shorter round the axis",
        "wrap.outside-face" => "The wrapped sketch runs off the face. Move it onto the face",
        "wrap.unsupported-outline" => "Wrap a region and its holes, with no region inside a hole",
        _ => {
            return KernelError::cannot(
                "This sketch cannot be wrapped onto this face",
                "try a simpler sketch or another face",
            );
        }
    };
    KernelError::InvalidInput(reason.into())
}

/// What a fill of a face says when Catallax cannot fill it.
const FILL_FACE: &str = "Fill a face with four straight or arc edges, at least one of them straight";

pub(super) fn fill_refusal(code: &str) -> KernelError {
    let reason = match code {
        "fill.unsupported-boundary" => FILL_FACE,
        "fill.face" => "Pick one face of the body to fill",
        "shapes.rational-patch-unproven" => "This boundary cannot be filled without folding. Move its corners apart",
        _ => return KernelError::cannot("This boundary cannot be filled", "try a simpler boundary"),
    };
    KernelError::InvalidInput(reason.into())
}

/// Lays the profile region onto a face of `target` by arc length.
pub(super) fn wrap(
    kernel: &CatallaxKernel,
    tag: &OpTag,
    target: BodyId,
    profile: BodyId,
    face: FaceId,
    params: &Wrap,
) -> KernelResult<OpResult> {
    let height = match params.mode {
        WrapMode::Scribe => None,
        WrapMode::Emboss | WrapMode::Deboss => Some(positive(params.height, "Height")?),
    };
    let (profile_step, body_step) = {
        let state = kernel.state()?;
        let sketch = state.get(profile)?;
        if sketch.solid.is_some() || sketch.approximate.is_some() {
            return Err(KernelError::InvalidInput("Select a closed sketch to wrap".into()));
        }
        (state.step(profile)?, state.step(target)?)
    };
    let refs = kernel.face_edit_refs(target, &[face])?;
    let Ok([face]) = <[_; 1]>::try_from(refs) else { return Err(face_in_pieces()) };
    // Catallax wraps onto the one face a pattern of origins matches.
    let catallax_recipe::FaceRef { face: Some(face), near: None, .. } = face else {
        return Err(face_in_pieces());
    };
    let native = Operation::Wrap {
        profile: profile_step,
        body: body_step,
        face,
        mode: match params.mode {
            WrapMode::Emboss => catallax_recipe::WrapMode::Emboss,
            WrapMode::Deboss => catallax_recipe::WrapMode::Deboss,
            WrapMode::Scribe => catallax_recipe::WrapMode::Scribe,
        },
        height,
    };
    let state = kernel.state()?;
    kernel.native(state, tag, OpKind::Wrap, target, &[target, profile], native, None, &[])
}

/// The stored form of a fill's boundary, refused first unless it is a closed path of three
/// or more lines and quarter-turn arcs. Catallax fills arcs under half a turn.
fn fill_boundary(path: &Sweep) -> KernelResult<serde_json::Value> {
    let invalid = |message: &str| KernelError::InvalidInput(message.into());
    if path.offset.is_some() {
        return Err(invalid("Fill the path as drawn, without an offset"));
    }
    if path.orientation == SweepOrientation::Screw
        || path.segments.iter().any(|s| matches!(s, PathSegment::Helix { .. } | PathSegment::Spline { .. }))
    {
        return Err(invalid("Use lines and arcs for the path to fill"));
    }
    if path.segments.len() < 3 {
        return Err(invalid("Fill a closed path of three or more lines and arcs"));
    }
    if path.segments.iter().any(|s| matches!(s, PathSegment::Arc { turn, .. } if *turn != ArcTurn::Quarter)) {
        return Err(invalid("Use arcs of a quarter turn. Split a longer arc into quarter turns"));
    }
    // Exact ends, so a path closes only where its last end is its start.
    let step = crate::sweep::path_step("closure", path)?;
    if step["segments"].as_array().and_then(|segments| segments.last()).map(|last| &last["to"]) != Some(&step["start"])
    {
        return Err(invalid("The path must end where it starts"));
    }
    stored_path(path)
}

/// A new sheet body of patches spanning a closed path.
pub(super) fn fill(kernel: &CatallaxKernel, tag: &OpTag, boundary: &Sweep) -> KernelResult<OpResult> {
    let stored = fill_boundary(boundary)?;
    let native = Operation::Fill { boundary: Some(path_placeholder()), body: None, face: None };
    let state = kernel.state()?;
    let step = serde_json::json!({"op":"native_body","native":native,"sweep":stored});
    kernel.operation(state, tag, OpKind::Fill, &[], step).map_err(|error| match error {
        KernelError::InvalidInput(message) if message == FILL_FACE => KernelError::InvalidInput(
            "This path cannot be filled. Try another arrangement of its lines and arcs".into(),
        ),
        other => other,
    })
}

fn direction(axis: [f64; 3]) -> KernelResult<catallax_recipe::Vector3> {
    if axis.iter().all(|v| *v == 0.0) {
        return Err(KernelError::InvalidInput("Choose a nonzero direction".into()));
    }
    native::vector(axis.into(), "Direction")
}

fn axis(point: [f64; 3], axis: [f64; 3]) -> KernelResult<Axis> {
    Ok(Axis { point: native::point(point.into(), "Axis point")?, direction: direction(axis)? })
}

fn positive(value: f64, name: &str) -> KernelResult<Number> {
    if value <= 0.0 {
        return Err(KernelError::InvalidInput(format!("{name} must be positive")));
    }
    native::number(value, name)
}

fn plane(point: [f64; 3], normal: [f64; 3]) -> KernelResult<Pose> {
    let [x, y, z] = normal;
    let length = x.hypot(y).hypot(z);
    if !length.is_finite() || length == 0.0 {
        return Err(KernelError::InvalidInput("Choose a nonzero plane normal".into()));
    }
    // Rotate +Z to the normal. Use the opposite pole for the lower hemisphere
    // to avoid cancellation near -Z. The recipe accepts non-unit quaternions.
    let q = if z >= 0.0 { [length + z, -y, x, 0.0] } else { [-y, length - z, 0.0, x] };
    let [w, x, y, z] = q.map(|v| native::number(v, "Plane normal"));
    Ok(Pose { rotation: [w?, x?, y?, z?], translation: native::vector(point.into(), "Point on plane")? })
}

/// The name a stored path's step takes once the recipe is converted; see
/// [`crate::named_path`].
fn path_placeholder() -> catallax_recipe::StepId {
    catallax_recipe::StepId::new("path").expect("constant step id")
}

/// The stored form of a path a shape edit reads, refused first if Catallax cannot read it.
fn stored_path(path: &Sweep) -> KernelResult<serde_json::Value> {
    if path.orientation == SweepOrientation::Screw {
        return Err(KernelError::InvalidInput("Use lines, arcs and splines for the path".into()));
    }
    crate::sweep::path_steps("stored", path)?;
    serde_json::to_value(path).map_err(|e| KernelError::InvalidInput(format!("path: {e}")))
}

/// A cut by a plane or a sheet, which also goes on on a body known only within a tolerance.
fn split(
    kernel: &CatallaxKernel,
    tag: &OpTag,
    target: BodyId,
    native: Operation,
    sweep: Option<serde_json::Value>,
) -> KernelResult<OpResult> {
    let state = kernel.state()?;
    kernel.native(state, tag, OpKind::Split, target, &[target], native.clone(), sweep.clone(), &[])
}

pub(super) fn apply(
    kernel: &CatallaxKernel,
    tag: &OpTag,
    target: BodyId,
    edit: ShapeEdit<BodyId>,
) -> KernelResult<OpResult> {
    let state = kernel.state()?;
    let body = state.step(target)?;
    let op = edit.kind();
    let native = match edit {
        ShapeEdit::Imprint { tool } => {
            if target == tool {
                return Err(KernelError::InvalidInput("Choose a different tool body".into()));
            }
            let native = Operation::Imprint {
                target: body,
                tool: Some(state.step(tool)?),
                path: None,
                direction: None,
                faces: Vec::new(),
            };
            return kernel.native(state, tag, op, target, &[target, tool], native, None, &[]);
        }
        ShapeEdit::Split { point, normal, keep_above } => {
            let native = Operation::Split {
                target: body,
                plane: Some(plane(point, normal)?),
                path: None,
                direction: None,
                keep: if keep_above { SplitSide::Above } else { SplitSide::Below },
            };
            drop(state);
            return split(kernel, tag, target, native, None);
        }
        ShapeEdit::SplitBySheet { path, direction: along, keep_above } => {
            let native = Operation::Split {
                target: body,
                plane: None,
                path: Some(path_placeholder()),
                direction: Some(direction(along)?),
                keep: if keep_above { SplitSide::Above } else { SplitSide::Below },
            };
            let stored = stored_path(&path)?;
            drop(state);
            return split(kernel, tag, target, native, Some(stored));
        }
        ShapeEdit::ImprintPath { path, direction: along, faces } => {
            if along.is_none() && !faces.is_empty() {
                return Err(KernelError::InvalidInput(
                    "Choose a direction to project the path onto chosen faces".into(),
                ));
            }
            let direction = along.map(direction).transpose()?;
            let stored = stored_path(&path)?;
            drop(state);
            let faces = kernel.face_edit_refs(target, &faces)?;
            let state = kernel.state()?;
            let native =
                Operation::Imprint { target: body, tool: None, path: Some(path_placeholder()), direction, faces };
            return kernel.native(state, tag, op, target, &[target], native, Some(stored), &[]);
        }
        ShapeEdit::Bend { point, axis: vector, toward, radius } => Operation::Bend {
            body,
            axis: axis(point, vector)?,
            toward: direction(toward)?,
            radius: positive(radius, "Bend radius")?,
        },
        ShapeEdit::Twist { point, axis: vector, angle, length } => Operation::Twist {
            body,
            axis: axis(point, vector)?,
            angle: native::degrees(angle, "Angle")?,
            length: positive(length, "Twist length")?,
        },
        ShapeEdit::FillFace { face } => {
            let face = face.ok_or_else(|| KernelError::InvalidInput("Pick the face to fill".into()))?;
            drop(state);
            let refs = kernel.face_edit_refs(target, &[face])?;
            let Ok([face]) = <[_; 1]>::try_from(refs) else { return Err(face_in_pieces()) };
            // Catallax fills the one face a pattern of origins matches.
            let catallax_recipe::FaceRef { face: Some(face), near: None, .. } = face else {
                return Err(face_in_pieces());
            };
            let state = kernel.state()?;
            let body = state.step(target)?;
            let native = Operation::Fill { boundary: None, body: Some(body), face: Some(face) };
            return kernel.native(state, tag, op, target, &[target], native, None, &[]);
        }
        ShapeEdit::Fill { .. } => {
            return Err(KernelError::InvalidInput("A filled path is a body of its own".into()));
        }
        ShapeEdit::ExtendSurface { along_v, target: parameter } => {
            drop(state);
            return sheet(kernel, tag, target, SheetEdit::Extend { along_v, parameter });
        }
    };
    kernel.native(state, tag, op, target, &[target], native, None, &[])
}

#[derive(Clone, Copy)]
pub(super) enum SheetEdit {
    Offset(f64),
    Extend { along_v: bool, parameter: f64 },
}

fn imported_sheet(solid: &Solid, edit: SheetEdit, dec: &mut Decider) -> KernelResult<Sheet> {
    let built = solid.app.checkpoint.built();
    let model = &built.model;
    let faces = model.faces_of_body(built.result);
    let [face] = faces.as_slice() else { return Err(not_a_patch()) };
    let refused = |refusal: catallax_numbers::Refusal| sheet_refusal(edit, &refusal);
    // This checks all four complete boundary rows. Never replace a trimmed face
    // by its larger carrier or turn a solid into one of its boundary sheets.
    let patch = catallax_topology::RationalPatchFace::of_chart_face(model, *face, dec)
        .map_err(|refusal| {
            let trimmed = ["one boundary loop", "additional trims"].iter().any(|why| refusal.detail.contains(why));
            if trimmed { not_a_patch() } else { refused(refusal) }
        })?
        .ok_or_else(not_a_patch)?;
    let carrier = patch.support().carrier();
    // Coordinates that are not fractions are the file's, and no choice of size changes them.
    let inexact = || KernelError::cannot("This surface cannot be offset or extended", "pick another surface");
    let controls = carrier
        .controls()
        .iter()
        .map(|p| Some([p.x.as_rational()?, p.y.as_rational()?, p.z.as_rational()?]))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(inexact)?;
    let weights = carrier.weights().iter().map(|w| w.as_rational()).collect::<Option<Vec<_>>>().ok_or_else(inexact)?;
    let source = RationalSplineSurface::new(
        carrier.degrees(),
        carrier.knots().map(<[_]>::to_vec),
        carrier.control_count(),
        controls,
        weights,
        dec,
    )
    .map_err(refused)?;
    Sheet::new("Surface", source, Default::default(), dec).map_err(refused)
}

fn change(sheet: &Sheet, edit: SheetEdit, dec: &mut Decider) -> KernelResult<Sheet> {
    let refused = |refusal: catallax_numbers::Refusal| sheet_refusal(edit, &refusal);
    match edit {
        SheetEdit::Extend { along_v, parameter } => {
            let axis = usize::from(along_v);
            let target = native::number(parameter, "Boundary")?;
            let [low, high] = sheet.surface().domain()[axis];
            if (low..=high).contains(&target.value()) {
                return Err(KernelError::InvalidInput(format!("Choose a boundary below {low} or above {high}")));
            }
            sheet.extend(axis, target.value(), dec).map_err(refused)
        }
        SheetEdit::Offset(distance) => {
            let distance = native::number(distance, "Distance")?;
            let options = &sheet.body().options;
            let certified = certified_offset(sheet.surface(), distance.value().clone(), &options.tolerance_mm, dec)
                .map_err(refused)?;
            Sheet::new("Offset", certified.net().clone(), options.clone(), dec).map_err(refused)
        }
    }
}

pub(super) fn sheet(kernel: &CatallaxKernel, tag: &OpTag, target: BodyId, edit: SheetEdit) -> KernelResult<OpResult> {
    let state = kernel.state()?;
    let input = state.get(target)?;
    let parent = input.solid.clone().filter(|s| s.app.is_surface());
    let previous = input.approximate.clone();
    let mut history = input.history.clone();
    drop(state);
    let op = match edit {
        SheetEdit::Offset(_) => OpKind::Offset,
        SheetEdit::Extend { .. } => OpKind::ExtendSurface,
    };
    let (result, work) = RequestPolicy::Edit.run(|| {
        let mut dec = Decider::default();
        let imported;
        let source = if let Some(solid) = &parent {
            imported = imported_sheet(solid, edit, &mut dec)?;
            &imported
        } else {
            previous.as_ref().and_then(|body| body.sheet()).ok_or_else(not_a_patch)?
        };
        change(source, edit, &mut dec)
    });
    if work.exhausted_here() {
        return Err(sheet_too_long(edit));
    }
    let mut state = kernel.state()?;
    let seq = state.id();
    let body = BodyId::from_raw(state.id());
    let approx = Approximate::from_sheet(result?, &mut state.next);
    let parents = parent.iter().map(|p| &p.ids).collect::<Vec<_>>();
    let record = approx.record(seq, tag, op, &parents, previous.as_deref());
    history.push(record.clone());
    state.bodies.insert(
        body,
        Stored {
            steps: Default::default(),
            result: format!("op_{seq}"),
            history,
            solid: None,
            approximate: Some(Arc::new(approx)),
        },
    );
    Ok(OpResult { body, record })
}

#[cfg(test)]
mod tests {
    use catallax_numbers::Refusal;

    use super::*;

    /// A refused offset or extension blames the surface only when the kernel does.
    #[test]
    fn a_surface_edit_says_the_cause_the_kernel_gave() {
        let (offset, extend) = (SheetEdit::Offset(2.0), SheetEdit::Extend { along_v: false, parameter: 2.0 });
        let said = |edit, code| sheet_refusal(edit, &Refusal::new(code, "a detail")).to_string();
        assert!(said(offset, OFFSET_MAY_FOLD).contains("could fold over itself"));
        for code in ["surface-body.offset-not-certified", "surface-body.offset-zero-normal"] {
            assert_eq!(
                said(offset, code),
                "This surface could not be offset, so try a smaller distance or the other side."
            );
        }
        assert!(said(extend, "surface-body.construction").starts_with("This surface could not be extended, so "));
        for edit in [offset, extend] {
            let why = said(edit, "numbers.operation-budget");
            assert!(why.contains("took too long") && !why.contains("four sides"), "{why}");
        }
    }
}
