//! Catallax `path` and `sweep` steps for line, arc and spline paths.
//!
//! The chain is checked here so a refusal reads plainly. Catallax still decides the
//! supported domain: its refusal codes, never its wording, reach the application.

use std::collections::BTreeSet;

use catallax_numbers::{Integer, Rational, Sign};
use catallax_recipe::{ElementId, Number, Operation};
use catallax_shapes::{RPoint3, RVector3};
use serde_json::{Value, json};
use soliddraft_kernel_api::*;

use crate::native;

const ENDPOINTS: &str = "Sweep needs two different finite endpoints";
const REFUSAL: &str = "This sweep could not finish. Try a simpler profile or path";
const PATH_REFUSED: &str = "This profile cannot be swept along this path";

fn invalid(message: &str) -> KernelError {
    KernelError::InvalidInput(message.into())
}

fn numbers(value: [f64; 3]) -> KernelResult<[Number; 3]> {
    if !value.iter().all(|v| v.is_finite()) {
        return Err(invalid(ENDPOINTS));
    }
    let [x, y, z] = value;
    Ok([native::number(x, "sweep path")?, native::number(y, "sweep path")?, native::number(z, "sweep path")?])
}

fn point(value: [f64; 3]) -> KernelResult<RPoint3> {
    let [x, y, z] = numbers(value)?.map(|n| n.value().clone());
    Ok(RPoint3::new(x, y, z))
}

fn vector(value: [f64; 3]) -> KernelResult<RVector3> {
    let [x, y, z] = numbers(value)?.map(|n| n.value().clone());
    Ok(RVector3::new(x, y, z))
}

fn text(point: &RPoint3) -> Value {
    json!([Number::new(point.x.clone()), Number::new(point.y.clone()), Number::new(point.z.clone())])
}

fn root(n: &Integer) -> Option<Integer> {
    if n.sign() == Sign::Negative {
        return None;
    }
    if n.is_zero() {
        return Some(Integer::zero());
    }
    let mut x = Integer::one().mul_pow2(n.bit_length().div_ceil(2));
    loop {
        let q = n.div_rem_floor(&x)?.0;
        let y = (&x + &q).div_rem_floor(&Integer::from_i64(2))?.0;
        if y >= x {
            return (&x * &x == *n).then_some(x);
        }
        x = y;
    }
}

/// The exact square root, when it is rational.
fn sqrt(n: &Rational) -> Option<Rational> {
    Rational::new(root(n.numerator())?, root(n.denominator())?)
}

/// Where an arc ends. Only an axis of rational length has a rational quarter turn.
fn arc_end(start: &RPoint3, centre: &RPoint3, axis: &RVector3, turn: ArcTurn) -> KernelResult<RPoint3> {
    let radius = start.minus(centre);
    if axis.is_zero() {
        return Err(invalid("An arc needs a nonzero axis"));
    }
    if radius.is_zero() {
        return Err(invalid("An arc needs a centre away from where it starts"));
    }
    if !radius.dot(axis).is_zero() {
        return Err(invalid("An arc's axis must be square to the line from its centre to where it starts"));
    }
    let across = |sign: i64| -> KernelResult<RVector3> {
        let length = sqrt(&axis.norm_squared()).ok_or_else(|| {
            KernelError::cannot("This arc's axis does not give exact ends", "set the axis along X, Y or Z")
        })?;
        Ok(axis.cross(&radius).scaled(&(Rational::from_i64(sign) / length)))
    };
    Ok(centre.plus(&match turn {
        ArcTurn::Quarter => across(1)?,
        ArcTurn::Half => radius.scaled(&Rational::from_i64(-1)),
        ArcTurn::ThreeQuarter => across(-1)?,
    }))
}

/// The Catallax `path` step for `path`, with exact arc ends. Refuses an invalid path,
/// and a path with an offset: a guide or a rail is used as drawn, and a sweep, a split
/// or an imprint reads its offset through [`path_steps`].
pub(super) fn path_step(tag: &str, path: &Sweep) -> KernelResult<Value> {
    if path.offset.is_some() {
        return Err(invalid("Use a guide or a rail as drawn, without an offset"));
    }
    drawn_step(&format!("{tag}_path"), path)
}

/// The steps that give a sweep, a split or an imprint its path, the last one named
/// `{tag}_path`: the path as drawn, then Catallax's offset of it when the path has one.
/// Refuses an invalid path or offset; a helix has no offset.
pub(super) fn path_steps(tag: &str, path: &Sweep) -> KernelResult<Vec<Value>> {
    let Some(offset) = &path.offset else { return Ok(vec![drawn_step(&format!("{tag}_path"), path)?]) };
    if path.segments.iter().any(|s| matches!(s, PathSegment::Helix { .. })) {
        return Err(invalid("Offset a path of lines, arcs and splines. A helix has no offset"));
    }
    // Catallax fits the offset within a thousandth of a millimetre, which must stay below
    // the distance.
    if !offset.distance.is_finite() || offset.distance.abs() <= 0.001 {
        return Err(invalid("Use an offset distance of more than 0.001 mm"));
    }
    if !offset.direction.iter().all(|v| v.is_finite()) || offset.direction == [0.0; 3] {
        return Err(invalid("Choose a nonzero plane normal for the offset"));
    }
    let drawn = format!("{tag}_drawn_path");
    Ok(vec![
        drawn_step(&drawn, path)?,
        json!({"id":format!("{tag}_path"), "op":"offset_path", "path":drawn,
            "direction":numbers(offset.direction)?, "distance":native::number(offset.distance, "offset distance")?}),
    ])
}

/// The Catallax `path` step `id` for the segments of `path` as drawn.
fn drawn_step(id: &str, path: &Sweep) -> KernelResult<Value> {
    if path.segments.is_empty() {
        return Err(invalid("Sweep needs at least one path segment"));
    }
    let screw = matches!(path.segments.as_slice(), [PathSegment::Helix { .. }]);
    if screw != (path.orientation == SweepOrientation::Screw)
        || (!screw && path.segments.iter().any(|s| matches!(s, PathSegment::Helix { .. })))
    {
        return Err(invalid("Use one helix for a screw sweep"));
    }
    let start = point(path.start)?;
    let mut previous = start.clone();
    let mut names = BTreeSet::new();
    let mut segments = Vec::with_capacity(path.segments.len());
    for segment in &path.segments {
        if ElementId::new(segment.id()).is_err() {
            return Err(invalid("Sweep path segment needs a valid name"));
        }
        if !names.insert(segment.id()) {
            return Err(invalid("Sweep path segments need different names"));
        }
        let mut step = match segment {
            PathSegment::Helix { id, centre, axis, angle, rise } => {
                if !angle.is_finite() || *angle == 0.0 || !rise.is_finite() || *rise == 0.0 || *axis == [0.0; 3] {
                    return Err(invalid("Choose a nonzero axis, rotation and rise for the helix"));
                }
                json!({"kind":"helix","id":id,"centre":numbers(*centre)?,"axis":numbers(*axis)?,
                    "angle":native::degrees(*angle,"rotation")?,"rise":native::number(*rise,"rise")?})
            }
            PathSegment::Line { id, to, .. } => {
                let to = point(*to)?;
                if to == previous {
                    return Err(invalid(ENDPOINTS));
                }
                previous = to;
                json!({"kind":"line", "id":id, "to":text(&previous)})
            }
            PathSegment::Spline { id, degree, control_points, weights, knots } => {
                let count = control_points.len();
                if *degree == 0 || *degree >= count {
                    return Err(invalid("A spline degree must be positive and less than its number of control points"));
                }
                if knots.len() != count + degree + 1 {
                    return Err(invalid("A spline needs one knot per control point plus its degree plus one"));
                }
                if weights.len() != count || weights.iter().any(|w| !w.is_finite() || *w <= 0.0) {
                    return Err(invalid("A spline needs one positive finite weight per control point"));
                }
                if knots.iter().any(|k| !k.is_finite())
                    || knots.windows(2).any(|k| k[0] > k[1])
                    || knots[..=*degree].iter().any(|k| *k != 0.0)
                    || knots[count..].iter().any(|k| *k != 1.0)
                    || knots[degree + 1..count].iter().any(|k| *k <= 0.0 || *k >= 1.0)
                    || knots[degree + 1..count].windows(degree + 1).any(|k| k[0] == k[*degree])
                {
                    return Err(invalid(
                        "Spline knots must be ordered, start at zero and end at one, with no interior knot repeated more than the degree",
                    ));
                }
                let points = control_points.iter().map(|p| point(*p)).collect::<KernelResult<Vec<_>>>()?;
                if points.first() != Some(&previous) {
                    return Err(invalid("A spline must start where the previous path segment ends"));
                }
                let values = |values: &[f64]| {
                    values.iter().map(|v| native::number(*v, "spline path")).collect::<KernelResult<Vec<_>>>()
                };
                previous = points.last().cloned().unwrap_or(previous);
                json!({"kind":"spline", "id":id, "degree":degree,
                    "control_points":points.iter().map(text).collect::<Vec<_>>(),
                    "weights":values(weights)?, "knots":values(knots)?})
            }
            PathSegment::Arc { id, centre, axis, turn, .. } => {
                let (centre, axis) = (point(*centre)?, vector(*axis)?);
                previous = arc_end(&previous, &centre, &axis, *turn)?;
                let [x, y, z] = [axis.x, axis.y, axis.z].map(Number::new);
                json!({"kind":"arc", "id":id, "centre":text(&centre), "to":text(&previous), "axis":[x, y, z]})
            }
        };
        if let Some(axis) = segment.corner_axis() {
            step["corner_axis"] = json!(numbers(axis)?);
        }
        segments.push(step);
    }
    Ok(json!({"id":id, "op":"path", "start":text(&start), "segments":segments}))
}

/// The Catallax `path` step of a stored sweep's parameters.
pub(super) fn stored_path(tag: &str, stored: &Value) -> KernelResult<Value> {
    path_step(tag, &stored_sweep(stored)?)
}

/// The steps of the path a split, an imprint, a fill or a sweep stored: see
/// [`path_steps`].
pub(super) fn stored_path_steps(tag: &str, stored: &Value) -> KernelResult<Vec<Value>> {
    path_steps(tag, &stored_sweep(stored)?)
}

fn stored_sweep(stored: &Value) -> KernelResult<Sweep> {
    serde_json::from_value(stored.clone()).map_err(|e| KernelError::InvalidInput(format!("stored sweep path: {e}")))
}

/// The tag whose `path` step holds the guide of the sweep tagged `tag`.
pub(super) fn guide_tag(tag: &str) -> String {
    format!("{tag}_guide")
}

/// Checks a guide and a twist before Catallax reads them. A turned sweep follows one
/// line, arc or spline, and its guide is one such piece too. A helix already turns its
/// profile about the helix axis.
pub(super) fn check_turn(path: &Sweep, guide: Option<&Sweep>, twist_deg: f64) -> KernelResult<()> {
    if !twist_deg.is_finite() {
        return Err(invalid("Choose a finite twist angle"));
    }
    if guide.is_none() && twist_deg == 0.0 {
        return Ok(());
    }
    if path.orientation == SweepOrientation::Screw {
        return Err(KernelError::cannot(
            "A helix cannot take a guide or a twist",
            "remove them or sweep along one line, arc or spline",
        ));
    }
    if path.segments.len() != 1 {
        return Err(KernelError::cannot(
            "A guide or a twist works only on a path of one piece",
            "use a single line, arc or spline",
        ));
    }
    let Some(guide) = guide else { return Ok(()) };
    match guide.segments.as_slice() {
        [PathSegment::Helix { .. }] => {
            return Err(KernelError::cannot("A helix cannot be a guide", "use a single line, arc or spline"));
        }
        [_] => {}
        _ => return Err(KernelError::cannot("A guide must be one piece", "use a single line, arc or spline")),
    }
    // The guide's own turn has no meaning: check its pieces as a path that keeps direction.
    path_step(&guide_tag("new"), &Sweep { orientation: SweepOrientation::Fixed, ..guide.clone() })?;
    if guide.start == path.start {
        return Err(invalid("Start the guide away from the path, beside the profile"));
    }
    Ok(())
}

/// The Catallax `sweep` step reading `{tag}_path`, and `{tag}_guide_path` when
/// `guide` is set. `twist` is the saved twist in degrees, or null.
pub(super) fn operation(
    tag: &str,
    profile: &Value,
    stored: &Value,
    guide: bool,
    twist: &Value,
) -> KernelResult<Operation> {
    let path: Sweep = serde_json::from_value(stored.clone())
        .map_err(|e| KernelError::InvalidInput(format!("stored sweep path: {e}")))?;
    let orientation = match path.orientation {
        SweepOrientation::Fixed => "fixed",
        SweepOrientation::FollowPath => "rotation_minimising",
        SweepOrientation::Screw => "screw",
    };
    let mut step = json!({
        "op":"sweep", "profile":profile, "path":format!("{tag}_path"), "orientation":orientation
    });
    if guide {
        step["guide"] = json!(format!("{}_path", guide_tag(tag)));
    }
    if let Some(degrees) = twist.as_f64().filter(|degrees| *degrees != 0.0) {
        step["twist"] = json!(native::degrees(degrees, "twist")?);
    }
    serde_json::from_value(step).map_err(|e| KernelError::InvalidInput(format!("stored sweep: {e}")))
}

/// What a person reads when Catallax refuses the offset of a path, whichever feature reads
/// it. `None` for other refusals and for an offset Catallax could not fit, which the
/// feature's own refusal covers.
pub(super) fn offset_refusal(code: &str) -> Option<KernelError> {
    let reason = match code {
        "offset.curve-folds" => "The offset reaches past the tightest bend of the path. Use a smaller distance",
        "offset.direction-along-tangent" => {
            "The path runs along the offset's plane normal. Choose a normal square to the path"
        }
        "offset.corner-trim" => {
            "The offsets beside a corner do not meet there. Use a smaller distance or a longer segment"
        }
        "offset.path-reverses" => "The path doubles back at a corner. Offset a path that turns less than a half turn",
        "offset.spline-corner" => "The spline has a sharp corner inside it. Split it there into two segments",
        _ => return None,
    };
    Some(invalid(reason))
}

/// What a person reads when a sweep does not build. `code` is Catallax's stable refusal.
/// The rational fit Catallax admitted a numerical body from: a B-rep of the fitted
/// surfaces, kept to measure the body within Catallax's enclosures.
pub(crate) struct Fitted {
    pub(crate) model: catallax_topology::Model,
    pub(crate) body: catallax_topology::BodyId,
}

// Screw sweeps and rail lofts have a separate admission path. Keep the checked
// numerical body and its origins, and the rational fit it was admitted from.
pub(super) fn build_fitted(
    recipe: &catallax_recipe::Recipe,
    dec: &mut catallax_numbers::Decider,
) -> Result<(catallax_app::EvaluatedApplicationOutcome, std::sync::Arc<Fitted>), catallax_app::Error> {
    use catallax_app::{Error, EvaluatedApplicationOutcome, NumericalApplicationBody, NumericalOptions};
    use std::sync::Arc;
    let candidate = catallax_features::general_sweep::prepare_recipe(recipe, NumericalOptions::default(), dec)
        .map_err(Error::Build)?;
    let (checked, (model, body)) = candidate
        .admit(
            |model, id, options, dec| {
                let (definition, trims) = catallax_features::numerical_embedding::definition_from_exact_model(
                    &model,
                    id,
                    recipe.name.clone(),
                    &options.tolerance_mm,
                    dec,
                )?;
                let body =
                    catallax_topology::numerical::build_with_native_trims(definition, trims, options.clone(), dec)?;
                Ok((body, (model, id)))
            },
            dec,
        )
        .map_err(|refusal| {
            Error::Build(catallax_features::BuildError::Geometry { step: recipe.result.clone(), refusal })
        })?;
    let outcome = EvaluatedApplicationOutcome::Numerical(Arc::new(NumericalApplicationBody::new(
        checked.body,
        Arc::new(checked.recipe),
        checked.face_origins,
    )));
    Ok((outcome, Arc::new(Fitted { model, body })))
}

pub(super) fn refusal(code: &str) -> KernelError {
    match code {
        "sweep.ellipse-profile" | "features.bezier-profile" => KernelError::cannot(
            "An ellipse or a spline in the profile cannot follow this path",
            "draw the profile with lines and arcs",
        ),
        "features.unsupported-path" | "sweep.spline-transport" | "shapes.rational-patch-unproven" => {
            KernelError::cannot(PATH_REFUSED, "try a path of lines and arcs or the other profile direction")
        }
        "sweep.screw-section" => invalid("Draw the profile in a plane through the helix axis, clear of the axis"),
        "sweep.screw-turns-meet" => {
            invalid("The turns of this helix would meet. Use a larger rise per turn or a smaller profile")
        }
        "sweep.motion-sample-tolerance" | "sweep.scale-sample-tolerance" => invalid(
            "The profile turns too sharply along this path to follow it closely. Use a gentler guide or a smaller twist",
        ),
        "sweep.spline-admissibility-unproven" => invalid(
            "This spline sweep was refused because the path may turn back or cross itself. Use a path that keeps moving away from the profile plane",
        ),
        "sweep.missing-corner-axis" => invalid("Set a turn axis where the path doubles back"),
        "path.corner-axis" => {
            invalid("A turn axis belongs only where the path doubles back, and must be square to the path")
        }
        _ => KernelError::Unsupported(REFUSAL.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: i64, y: i64, z: i64) -> RPoint3 {
        RPoint3::new(Rational::from_i64(x), Rational::from_i64(y), Rational::from_i64(z))
    }

    fn v(x: i64, y: i64, z: i64) -> RVector3 {
        RVector3::new(Rational::from_i64(x), Rational::from_i64(y), Rational::from_i64(z))
    }

    #[test]
    fn exact_ends_follow_the_right_hand_rule_for_any_rational_axis_length() {
        let (start, centre) = (p(0, 0, 4), p(0, 5, 4));
        assert_eq!(arc_end(&start, &centre, &v(-2, 0, 0), ArcTurn::Quarter).unwrap(), p(0, 5, 9));
        assert_eq!(arc_end(&start, &centre, &v(-2, 0, 0), ArcTurn::Half).unwrap(), p(0, 10, 4));
        assert_eq!(arc_end(&start, &centre, &v(-2, 0, 0), ArcTurn::ThreeQuarter).unwrap(), p(0, 5, -1));
    }

    #[test]
    fn an_axis_of_irrational_length_has_only_a_half_turn() {
        let (start, centre) = (p(1, -1, 0), p(0, 0, 0));
        let axis = v(1, 1, 0);
        assert_eq!(arc_end(&start, &centre, &axis, ArcTurn::Half).unwrap(), p(-1, 1, 0));
        let refused = arc_end(&start, &centre, &axis, ArcTurn::Quarter).unwrap_err().to_string();
        assert!(refused.contains("set the axis along X, Y or Z"), "{refused}");
    }

    #[test]
    fn decimal_inputs_stay_exact_through_a_following_arc() {
        let line = PathSegment::Line { id: "rise".into(), to: [0.1, 0.2, 0.3], corner_axis: None };
        let arc = PathSegment::Arc {
            id: "bend".into(),
            centre: [0.1, 0.7, 0.3],
            axis: [-1.0, 0.0, 0.0],
            turn: ArcTurn::Quarter,
            corner_axis: None,
        };
        let path = Sweep {
            start: [0.1, 0.2, 0.0],
            segments: vec![line, arc],
            orientation: SweepOrientation::FollowPath,
            offset: None,
        };
        let step = path_step("t", &path).unwrap();
        assert_eq!(step["segments"][1]["to"], json!(["0.1", "0.7", "0.8"]));
    }

    #[test]
    fn a_turned_sweep_names_its_guide_and_keeps_its_twist() {
        let path = json!(Sweep::line([0.0; 3], [0.0, 0.0, 10.0], "travel"));
        let turned =
            serde_json::to_value(operation("t", &json!("t_profile"), &path, true, &json!(22.5)).unwrap()).unwrap();
        assert_eq!(turned["guide"], "t_guide_path");
        assert!(turned["twist"].to_string().contains("22.5"), "{turned}");
        // A plain sweep writes neither, so its step stays the one saved before guides.
        let plain =
            serde_json::to_value(operation("t", &json!("t_profile"), &path, false, &Value::Null).unwrap()).unwrap();
        assert!(plain.get("guide").is_none() && plain.get("twist").is_none(), "{plain}");
        let zero =
            serde_json::to_value(operation("t", &json!("t_profile"), &path, false, &json!(0.0)).unwrap()).unwrap();
        assert_eq!(zero, plain);
    }

    #[test]
    fn turns_the_kernel_cannot_follow_say_what_to_use_instead() {
        let line = Sweep::line([0.0; 3], [0.0, 0.0, 10.0], "travel");
        let beside = Sweep::line([5.0, 0.0, 0.0], [0.0, 5.0, 10.0], "guide");
        assert!(check_turn(&line, None, 0.0).is_ok());
        assert!(check_turn(&line, Some(&beside), 30.0).is_ok());
        let mut chain = line.clone();
        chain.segments.push(PathSegment::Line { id: "more".into(), to: [0.0, 0.0, 20.0], corner_axis: None });
        let helix = Sweep {
            start: [8.0, 0.0, 0.0],
            segments: vec![PathSegment::Helix {
                id: "turns".into(),
                centre: [0.0; 3],
                axis: [0.0, 0.0, 1.0],
                angle: 720.0,
                rise: 3.0,
            }],
            orientation: SweepOrientation::Screw,
            offset: None,
        };
        let mut long_guide = beside.clone();
        long_guide.segments.push(PathSegment::Line { id: "more".into(), to: [0.0, 5.0, 20.0], corner_axis: None });
        for (path, guide, twist) in
            [(&chain, None, 10.0), (&helix, None, 10.0), (&helix, Some(&beside), 0.0), (&line, Some(&long_guide), 0.0)]
        {
            let refused = check_turn(path, guide, twist).unwrap_err().to_string();
            assert!(refused.contains("line, arc or spline."), "{refused}");
        }
        let on_path = Sweep::line([0.0; 3], [5.0, 0.0, 10.0], "guide");
        assert!(check_turn(&line, Some(&on_path), 0.0).unwrap_err().to_string().contains("away from the path"));
        assert!(check_turn(&line, None, f64::NAN).unwrap_err().to_string().contains("finite"));
    }

    #[test]
    fn an_offset_path_reads_its_offset_of_the_path_as_drawn() {
        let mut path = Sweep::line([0.0, 12.0, 10.0], [40.0, 12.0, 10.0], "travel");
        assert_eq!(path_steps("t", &path).unwrap(), vec![path_step("t", &path).unwrap()]);
        path.offset = Some(PathOffset { distance: -2.5, direction: [0.0, 0.0, 1.0] });
        let steps = path_steps("t", &path).unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!((&steps[0]["id"], &steps[0]["op"]), (&json!("t_drawn_path"), &json!("path")));
        assert_eq!(
            (&steps[1]["id"], &steps[1]["op"], &steps[1]["path"]),
            (&json!("t_path"), &json!("offset_path"), &json!("t_drawn_path"))
        );
        let number = |value: &Value| serde_json::from_value::<Number>(value.clone()).unwrap().value().clone();
        assert_eq!(number(&steps[1]["distance"]), Number::parse("-2.5").unwrap().value().clone());
        let direction: Vec<_> = steps[1]["direction"].as_array().unwrap().iter().map(number).collect();
        assert_eq!(direction, ["0", "0", "1"].map(|n| Number::parse(n).unwrap().value().clone()));
        for step in steps {
            serde_json::from_value::<catallax_recipe::Step>(step).expect("a recipe step");
        }
        // A guide or a rail is used as drawn.
        assert!(path_step("t", &path).unwrap_err().to_string().contains("without an offset"));
        let guide = Sweep { offset: path.offset, ..Sweep::line([5.0, 0.0, 0.0], [5.0, 0.0, 10.0], "guide") };
        let refused = check_turn(&Sweep::line([0.0; 3], [0.0, 0.0, 10.0], "travel"), Some(&guide), 0.0);
        assert!(refused.unwrap_err().to_string().contains("without an offset"));
        let helix = Sweep {
            start: [5.0, 0.0, 0.0],
            segments: vec![PathSegment::Helix {
                id: "h".into(),
                centre: [0.0; 3],
                axis: [0.0, 0.0, 1.0],
                angle: 720.0,
                rise: 4.0,
            }],
            orientation: SweepOrientation::Screw,
            offset: path.offset,
        };
        assert!(path_steps("t", &helix).unwrap_err().to_string().contains("A helix has no offset"));
        assert!(offset_refusal("offset.curve-folds").unwrap().to_string().contains("tightest bend"));
        assert!(offset_refusal("offset.not-certified").is_none() && offset_refusal("sweep.screw-section").is_none());
        for (distance, direction, expected) in [
            (0.0005, [0.0, 0.0, 1.0], "more than 0.001 mm"),
            (f64::NAN, [0.0, 0.0, 1.0], "more than 0.001 mm"),
            (2.0, [0.0; 3], "nonzero plane normal"),
        ] {
            path.offset = Some(PathOffset { distance, direction });
            let refused = path_steps("t", &path).unwrap_err().to_string();
            assert!(refused.contains(expected), "{refused}");
        }
    }

    #[test]
    fn invalid_paths_are_refused_in_plain_words() {
        let arc = |centre, axis| Sweep {
            start: [0.0; 3],
            segments: vec![PathSegment::Arc { id: "a".into(), centre, axis, turn: ArcTurn::Half, corner_axis: None }],
            orientation: SweepOrientation::FollowPath,
            offset: None,
        };
        for (path, expected) in [
            (arc([0.0, 5.0, 0.0], [0.0; 3]), "nonzero axis"),
            (arc([0.0; 3], [1.0, 0.0, 0.0]), "centre away"),
            (arc([0.0, 5.0, 0.0], [0.0, 1.0, 0.0]), "square to the line"),
            (Sweep { segments: vec![], ..arc([0.0, 5.0, 0.0], [1.0, 0.0, 0.0]) }, "at least one"),
            (Sweep::line([0.0; 3], [f64::NAN; 3], "t"), "finite"),
            (Sweep::line([0.0; 3], [1.0; 3], "Not A Name"), "valid name"),
        ] {
            let refused = path_step("t", &path).unwrap_err().to_string();
            assert!(refused.contains(expected), "{refused}");
        }
        let mut twice = Sweep::line([0.0; 3], [1.0; 3], "t");
        twice.segments.push(PathSegment::Line { id: "t".into(), to: [2.0; 3], corner_axis: None });
        assert!(path_step("t", &twice).unwrap_err().to_string().contains("different names"));
    }
}
