//! Body edits that keep the target's history and any separate tool body.

use std::sync::Arc;

use catallax_numbers::Decider;
use catallax_recipe::{Axis, Number, Operation, Pose, SplitSide};
use catallax_shapes::spline_tools::RationalSplineSurface;
use catallax_topology::numerical::surface::{SplineSurfaceBody, certified_offset};
use soliddraft_kernel_api::*;

use crate::{CatallaxKernel, RequestPolicy, Solid, Stored, approximate::Approximate, native};

/// A face the kernel cannot tell apart from its neighbours, which came from one face.
fn face_in_pieces() -> KernelError {
    KernelError::cannot("This face is one of several pieces of a cut face", "pick a face that is in one piece")
}

/// A surface body whose sheet cannot be offset or extended.
fn fixed_sheet() -> KernelError {
    KernelError::cannot("This surface cannot be offset or extended", "pick an untrimmed surface with four sides")
}

pub(super) fn refusal(code: &str) -> KernelError {
    let reason = match code {
        "deform.bend-axis" => "Move the bend axis outside the body",
        "deform.bend-overlap" => "Use a larger radius so the body bends less than one turn",
        "deform.definition" => "Check the axis, direction and dimensions",
        "deform.fit" => "Try a smaller deformation or a larger radius",
        "boolean.imprint-off-body" => "Choose a tool or path that crosses the body's faces",
        "boolean.imprint-open-end" => "The imprint must close or reach the edge of the face",
        "boolean.imprint-slit" => "One cut from edge to edge of a closed band leaves it in one piece. Add a second cut",
        "boolean.split-sheet-open" => "The path must sweep a sheet that cuts all the way through the body",
        "boolean.split-sheet-joins" | "features.split-side" => {
            "The sheet leaves one piece on both of its sides. Choose a path that divides the body"
        }
        "features.sheet-along-direction" => "A line along the direction sweeps no sheet. Choose another direction",
        "features.sheet-arc-in-plane" => {
            "An arc whose plane holds the direction sweeps no sheet. Choose another direction"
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
        _ => return KernelError::cannot("This boundary cannot be filled", "use four straight or arc edges"),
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
    let state = kernel.state()?;
    let sketch = state.get(profile)?;
    if sketch.solid.is_some() || sketch.approximate.is_some() {
        return Err(KernelError::InvalidInput("Select a closed sketch to wrap".into()));
    }
    let solid = state.feature_solid(target)?;
    // Catallax wraps onto the one face a pattern of origins matches.
    let catallax_recipe::FaceRef { face: Some(face), near: None, .. } = solid.face_ref(face, target)? else {
        return Err(face_in_pieces());
    };
    let native = Operation::Wrap {
        profile: state.step(profile)?,
        body: state.step(target)?,
        face,
        mode: match params.mode {
            WrapMode::Emboss => catallax_recipe::WrapMode::Emboss,
            WrapMode::Deboss => catallax_recipe::WrapMode::Deboss,
            WrapMode::Scribe => catallax_recipe::WrapMode::Scribe,
        },
        height,
    };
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
        ShapeEdit::Split { point, normal, keep_above } => Operation::Split {
            target: body,
            plane: Some(plane(point, normal)?),
            path: None,
            direction: None,
            keep: if keep_above { SplitSide::Above } else { SplitSide::Below },
        },
        ShapeEdit::SplitBySheet { path, direction: along, keep_above } => {
            let native = Operation::Split {
                target: body,
                plane: None,
                path: Some(path_placeholder()),
                direction: Some(direction(along)?),
                keep: if keep_above { SplitSide::Above } else { SplitSide::Below },
            };
            let stored = stored_path(&path)?;
            return kernel.native(state, tag, op, target, &[target], native, Some(stored), &[]);
        }
        ShapeEdit::ImprintPath { path, direction: along, faces } => {
            if along.is_none() && !faces.is_empty() {
                return Err(KernelError::InvalidInput(
                    "Choose a direction to project the path onto chosen faces".into(),
                ));
            }
            let solid = state.feature_solid(target)?;
            let faces = faces.into_iter().map(|face| solid.face_ref(face, target)).collect::<KernelResult<Vec<_>>>()?;
            let native = Operation::Imprint {
                target: body,
                tool: None,
                path: Some(path_placeholder()),
                direction: along.map(direction).transpose()?,
                faces,
            };
            let stored = stored_path(&path)?;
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
            angle: native::number(angle, "Angle")?,
            length: positive(length, "Twist length")?,
        },
        ShapeEdit::FillFace { face } => {
            let face = face.ok_or_else(|| KernelError::InvalidInput("Pick the face to fill".into()))?;
            let solid = state.feature_solid(target)?;
            // Catallax fills the one face a pattern of origins matches.
            let catallax_recipe::FaceRef { face: Some(face), near: None, .. } = solid.face_ref(face, target)? else {
                return Err(face_in_pieces());
            };
            Operation::Fill { boundary: None, body: Some(body), face: Some(face) }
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

pub(super) enum SheetEdit {
    Offset(f64),
    Extend { along_v: bool, parameter: f64 },
}

fn imported_sheet(solid: &Solid, dec: &mut Decider) -> KernelResult<SplineSurfaceBody> {
    let built = solid.app.checkpoint.built();
    let model = &built.model;
    let faces = model.faces_of_body(built.result);
    let [face] = faces.as_slice() else { return Err(fixed_sheet()) };
    // This checks all four complete boundary rows. Never replace a trimmed face
    // by its larger carrier or turn a solid into one of its boundary sheets.
    let patch = catallax_topology::RationalPatchFace::of_chart_face(model, *face, dec)
        .map_err(|_| fixed_sheet())?
        .ok_or_else(fixed_sheet)?;
    let carrier = patch.support().carrier();
    let controls = carrier
        .controls()
        .iter()
        .map(|p| Some([p.x.as_rational()?, p.y.as_rational()?, p.z.as_rational()?]))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(fixed_sheet)?;
    let weights =
        carrier.weights().iter().map(|w| w.as_rational()).collect::<Option<Vec<_>>>().ok_or_else(fixed_sheet)?;
    let source = RationalSplineSurface::new(
        carrier.degrees(),
        carrier.knots().map(<[_]>::to_vec),
        carrier.control_count(),
        controls,
        weights,
        dec,
    )
    .map_err(|_| fixed_sheet())?;
    SplineSurfaceBody::new("Surface", source, Default::default(), dec).map_err(|_| fixed_sheet())
}

fn change(sheet: &SplineSurfaceBody, edit: SheetEdit, dec: &mut Decider) -> KernelResult<SplineSurfaceBody> {
    match edit {
        SheetEdit::Extend { along_v, parameter } => {
            let axis = usize::from(along_v);
            let target = native::number(parameter, "Boundary")?;
            let [low, high] = sheet.surface().domain()[axis];
            if (low..=high).contains(&target.value()) {
                return Err(KernelError::InvalidInput(format!("Choose a boundary below {low} or above {high}")));
            }
            sheet.extend(axis, target.value().clone(), dec).map_err(|_| fixed_sheet())
        }
        SheetEdit::Offset(distance) => {
            let distance = native::number(distance, "Distance")?;
            let options = sheet.body().options();
            let certified = certified_offset(sheet.surface(), distance.value().clone(), &options.tolerance_mm, dec)
                .map_err(|_| fixed_sheet())?;
            SplineSurfaceBody::new("Offset", certified.net().clone(), options.clone(), dec).map_err(|_| fixed_sheet())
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
            imported = imported_sheet(solid, &mut dec)?;
            &imported
        } else {
            previous.as_ref().and_then(|body| body.sheet()).ok_or_else(fixed_sheet)?
        };
        change(source, edit, &mut dec)
    });
    if work.exhausted_here() {
        return Err(fixed_sheet());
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
