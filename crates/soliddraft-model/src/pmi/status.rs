//! Nominal CAD comparisons, not inspection results. Measurement providers supply checked
//! geometry and independent design targets; the current shape cannot define its own target.

use soliddraft_kernel_api::pmi::{
    Anchor, DatumRef, Feature, GdtCharacteristic, MaterialCondition, Pmi, PmiItem, PmiKind, PositionFrame, SizeKind,
    Tolerance,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Indeterminate {
    UnresolvedFace,
    UnresolvedDatum,
    MissingNominal,
    MissingMeasurement,
    InvalidNominal,
    InvalidMeasurement,
    InvalidLimits,
    DatumFrameMismatch,
    Unsupported(&'static str),
}

impl Indeterminate {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::UnresolvedFace => "A controlled face could not be resolved.",
            Self::UnresolvedDatum => "A datum could not be resolved.",
            Self::MissingNominal => "No independent design nominal is available.",
            Self::MissingMeasurement => "No CAD measurement is available.",
            Self::InvalidNominal => "The design nominal is not a valid number for this check.",
            Self::InvalidMeasurement => "The CAD measurement is not a valid number for this check.",
            Self::InvalidLimits => "A valid numerical tolerance interval could not be established.",
            Self::DatumFrameMismatch => "The design target and measured axis must use the specified datum order.",
            Self::Unsupported(reason) => reason,
        }
    }
}

/// Inclusive limits in millimetres. Position reports diametral error, not radial error.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Comparison {
    pub(crate) measured_mm: f64,
    pub(crate) lower_mm: f64,
    pub(crate) upper_mm: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Status {
    InTolerance(Comparison),
    OutOfTolerance(Comparison),
    Indeterminate(Indeterminate),
}

/// A known failure takes precedence; any unchecked contributor prevents a passing face.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Verdict {
    InTolerance,
    Indeterminate,
    OutOfTolerance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckKind {
    Cylinder(SizeKind),
    Location,
    SlotLength,
    SlotWidth,
    Width,
    EdgeBreak,
    Geometric(GdtCharacteristic),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Contributor<'a> {
    pub(crate) item_id: &'a str,
    pub(crate) kind: CheckKind,
    /// Zero-based feature index for a size or geometric control, including a pattern.
    pub(crate) member: Option<usize>,
    pub(crate) status: Status,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct FaceStatus<'a> {
    pub(crate) contributors: Vec<Contributor<'a>>,
}

impl FaceStatus<'_> {
    /// No applicable tolerance is not a passing result.
    pub(crate) fn verdict(&self) -> Option<Verdict> {
        self.contributors
            .iter()
            .map(|control| match control.status {
                Status::InTolerance(_) => Verdict::InTolerance,
                Status::OutOfTolerance(_) => Verdict::OutOfTolerance,
                Status::Indeterminate(_) => Verdict::Indeterminate,
            })
            .max()
    }
}

pub(crate) enum DimensionCheck<'a, F> {
    Cylinder {
        size: SizeKind,
        /// Which feature of the item. The part's own provider is handed that feature's
        /// faces and does not need its place in the pattern.
        #[allow(dead_code)]
        member: usize,
        faces: &'a [F],
    },
    Location {
        from: &'a Anchor<F>,
        to: &'a Anchor<F>,
    },
    SlotLength(&'a [Feature<F>; 2]),
    SlotWidth(&'a [Feature<F>; 2]),
    Width(&'a [Feature<F>; 2]),
}

pub(crate) struct DimensionMeasurement {
    pub(crate) measured_mm: f64,
    /// Independently specified target, if one is known outside the PMI item.
    pub(crate) nominal_mm: Option<f64>,
}

/// Ordered primary, secondary and tertiary planar datums. The provider must resolve
/// them and establish the same frame convention for the basic target and measured axis.
pub(crate) type DatumFrame<'a> = [&'a str; 3];

pub(crate) struct PositionCheck<'a, F> {
    /// Which feature of the item; see [`DimensionCheck::Cylinder`].
    #[allow(dead_code)]
    pub(crate) member: usize,
    pub(crate) faces: &'a [F],
    pub(crate) frame: DatumFrame<'a>,
}

pub(crate) struct PositionMeasurement<'a> {
    pub(crate) nominal_frame: DatumFrame<'a>,
    pub(crate) nominal_xy_mm: [f64; 2],
    pub(crate) measured_frame: DatumFrame<'a>,
    /// Endpoints of the checked cylindrical axis over the controlled feature's full
    /// extent, in the transverse plane of a nominal axis normal to the primary datum.
    pub(crate) axis_xy_mm: [[f64; 2]; 2],
}

/// Compare every applicable control on a durable face reference, in PMI order. Providers
/// must refuse unresolved references and unsupported geometry (including noncylindrical
/// position features), not approximate measurements from a tessellation.
pub(crate) fn face_status<'a, F: PartialEq>(
    pmi: &'a Pmi<F>,
    face: &F,
    mut dimension: impl FnMut(&'a PmiItem<F>, DimensionCheck<'a, F>) -> Result<DimensionMeasurement, Indeterminate>,
    mut position: impl FnMut(&'a PmiItem<F>, PositionCheck<'a, F>) -> Result<PositionMeasurement<'a>, Indeterminate>,
) -> FaceStatus<'a> {
    let mut result = FaceStatus::default();
    for item in &pmi.items {
        let mut add = |kind, member, status: Result<Status, Indeterminate>| {
            result.contributors.push(Contributor {
                item_id: &item.id,
                kind,
                member,
                status: status.unwrap_or_else(Status::Indeterminate),
            });
        };
        let mut dimension =
            |tolerance, nominal, request| compare_dimension(tolerance, nominal, || dimension(item, request));
        match &item.kind {
            PmiKind::Size { size, features, tolerance, thread, nominal, .. } if *tolerance != Tolerance::Basic => {
                for (member, faces) in features.iter().enumerate().filter(|(_, faces)| faces.contains(face)) {
                    let status = if thread.is_some() {
                        Err(Indeterminate::Unsupported("SolidDraft does not evaluate threaded feature size."))
                    } else {
                        dimension(*tolerance, *nominal, DimensionCheck::Cylinder { size: *size, member, faces })
                    };
                    add(CheckKind::Cylinder(*size), Some(member), status);
                }
            }
            PmiKind::Hole { pilot, tolerance, thread, .. }
                if *tolerance != Tolerance::Basic && pilot.contains(face) =>
            {
                let size = SizeKind::Diameter;
                let status = if thread.is_some() {
                    Err(Indeterminate::Unsupported("SolidDraft does not evaluate threaded feature size."))
                } else {
                    dimension(*tolerance, None, DimensionCheck::Cylinder { size, member: 0, faces: pilot })
                };
                add(CheckKind::Cylinder(size), Some(0), status);
            }
            PmiKind::Location { from, to, tolerance, nominal }
                if *tolerance != Tolerance::Basic && (from.feature.contains(face) || to.feature.contains(face)) =>
            {
                add(CheckKind::Location, None, dimension(*tolerance, *nominal, DimensionCheck::Location { from, to }));
            }
            PmiKind::Slot { flats, ends, tolerance } if *tolerance != Tolerance::Basic => {
                if flats.iter().any(|faces| faces.contains(face)) {
                    add(CheckKind::SlotWidth, None, dimension(*tolerance, None, DimensionCheck::SlotWidth(flats)));
                }
                if ends.iter().any(|faces| faces.contains(face)) {
                    add(CheckKind::SlotLength, None, dimension(*tolerance, None, DimensionCheck::SlotLength(ends)));
                }
            }
            PmiKind::Width { flats, tolerance }
                if *tolerance != Tolerance::Basic && flats.iter().any(|faces| faces.contains(face)) =>
            {
                add(CheckKind::Width, None, dimension(*tolerance, None, DimensionCheck::Width(flats)));
            }
            PmiKind::EdgeBreak { bevel, .. } if bevel.contains(face) => {
                add(
                    CheckKind::EdgeBreak,
                    None,
                    Err(Indeterminate::Unsupported("SolidDraft does not evaluate edge break bounds.")),
                );
            }
            PmiKind::Gdt { characteristic, tolerance, diameter, material, datums, features } => {
                for (member, faces) in features.iter().enumerate().filter(|(_, faces)| faces.contains(face)) {
                    let status = if *characteristic != GdtCharacteristic::Position {
                        Err(Indeterminate::Unsupported("SolidDraft does not evaluate this geometric characteristic."))
                    } else {
                        check_position(*tolerance, *diameter, *material, datums, |frame| {
                            position(item, PositionCheck { member, faces, frame })
                        })
                    };
                    add(CheckKind::Geometric(*characteristic), Some(member), status);
                }
            }
            PmiKind::PositionControl(control) => {
                for (member, faces) in control.features.iter().enumerate().filter(|(_, faces)| faces.contains(face)) {
                    let status = match &control.frame {
                        PositionFrame::Single { segment, projected_zone: None } => check_position(
                            segment.value_mm.value(),
                            segment.diameter_zone,
                            segment.material,
                            &segment.datums,
                            |frame| position(item, PositionCheck { member, faces, frame }),
                        ),
                        PositionFrame::Single { projected_zone: Some(_), .. } => {
                            Err(Indeterminate::Unsupported("SolidDraft does not evaluate projected position zones."))
                        }
                        PositionFrame::Composite { .. } => {
                            Err(Indeterminate::Unsupported("SolidDraft does not evaluate composite position frames."))
                        }
                    };
                    add(CheckKind::Geometric(GdtCharacteristic::Position), Some(member), status);
                }
            }
            // These items do not themselves give a numerical tolerance to check.
            PmiKind::Datum { .. }
            | PmiKind::DatumTarget(_)
            | PmiKind::BasicAngle { .. }
            | PmiKind::Chamfer { .. }
            | PmiKind::EdgeBreak { .. }
            | PmiKind::Hole { .. }
            | PmiKind::Width { .. }
            | PmiKind::SurfaceFinish { .. }
            | PmiKind::Knurl { .. }
            | PmiKind::FaceNote { .. }
            | PmiKind::Size { .. }
            | PmiKind::Location { .. }
            | PmiKind::Slot { .. } => {}
        }
    }
    result
}

fn compare_dimension(
    tolerance: Tolerance,
    nominal: Option<f64>,
    measure: impl FnOnce() -> Result<DimensionMeasurement, Indeterminate>,
) -> Result<Status, Indeterminate> {
    if tolerance.problem().is_some() {
        return Err(Indeterminate::InvalidLimits);
    }
    let (upper, lower) = tolerance.deviations().ok_or(Indeterminate::Unsupported(match tolerance {
        Tolerance::Fit { .. } => "The fit class has no known numerical limits.",
        _ => "No numerical tolerance limits are specified for this dimension.",
    }))?;
    let measured = measure()?;
    let nominal = nominal.or(measured.nominal_mm).ok_or(Indeterminate::MissingNominal)?;
    if !nominal.is_finite() || nominal < 0.0 {
        return Err(Indeterminate::InvalidNominal);
    }
    compare(measured.measured_mm, decimal_sum(nominal, lower), decimal_sum(nominal, upper))
}

fn check_position<'a>(
    tolerance: f64,
    diameter: bool,
    material: MaterialCondition,
    datums: &'a [DatumRef],
    measure: impl FnOnce(DatumFrame<'a>) -> Result<PositionMeasurement<'a>, Indeterminate>,
) -> Result<Status, Indeterminate> {
    if !diameter {
        return Err(Indeterminate::Unsupported("SolidDraft evaluates only cylindrical position zones."));
    }
    if !material.is_regardless() {
        return Err(Indeterminate::Unsupported("SolidDraft does not evaluate position with a material modifier."));
    }
    let frame = datum_frame(datums)?;
    compare_position(tolerance, frame, || measure(frame))
}

fn datum_frame(datums: &[DatumRef]) -> Result<DatumFrame<'_>, Indeterminate> {
    let [a, b, c] = datums else {
        return Err(Indeterminate::Unsupported("Position requires three ordered datums for this check."));
    };
    let frame = [a.letter.as_str(), b.letter.as_str(), c.letter.as_str()];
    if datums.iter().any(|datum| !datum.material.is_regardless()) {
        return Err(Indeterminate::Unsupported("SolidDraft does not evaluate datum material modifiers."));
    }
    if frame.iter().any(|letter| letter.is_empty() || letter.contains('-'))
        || frame[0] == frame[1]
        || frame[0] == frame[2]
        || frame[1] == frame[2]
    {
        return Err(Indeterminate::Unsupported("Position requires distinct, single datum references."));
    }
    Ok(frame)
}

fn compare_position<'a>(
    tolerance: f64,
    frame: DatumFrame<'a>,
    measure: impl FnOnce() -> Result<PositionMeasurement<'a>, Indeterminate>,
) -> Result<Status, Indeterminate> {
    if !tolerance.is_finite() || tolerance <= 0.0 {
        return Err(Indeterminate::InvalidLimits);
    }
    let measured = measure()?;
    if measured.nominal_frame != frame || measured.measured_frame != frame {
        return Err(Indeterminate::DatumFrameMismatch);
    }
    let [x, y] = measured.nominal_xy_mm;
    if !x.is_finite() || !y.is_finite() {
        return Err(Indeterminate::InvalidNominal);
    }
    if !measured.axis_xy_mm.iter().flatten().all(|v| v.is_finite()) {
        return Err(Indeterminate::InvalidMeasurement);
    }
    // The maximum distance of a straight axis from a parallel line occurs at an endpoint.
    let [start, end] = measured.axis_xy_mm.map(|[mx, my]| decimal_sum(mx, -x).hypot(decimal_sum(my, -y)));
    compare(2.0 * start.max(end), 0.0, tolerance)
}

fn compare(measured: f64, lower: f64, upper: f64) -> Result<Status, Indeterminate> {
    if !measured.is_finite() || measured < 0.0 {
        return Err(Indeterminate::InvalidMeasurement);
    }
    if !lower.is_finite() || !upper.is_finite() || lower >= upper {
        return Err(Indeterminate::InvalidLimits);
    }
    let values = Comparison { measured_mm: measured, lower_mm: lower, upper_mm: upper };
    Ok(if (lower..=upper).contains(&measured) { Status::InTolerance(values) } else { Status::OutOfTolerance(values) })
}

/// The sum of two numbers taken as decimals. Each is read as the shortest decimal that
/// gives it back, the two are added digit for digit, and the answer is the number
/// nearest that sum. Sizes and limits are stated as decimals, and binary addition of
/// two of them can miss the decimal sum by one step: 8.1 and 0.2 give the number below
/// 8.3, which would put a part measuring 8.3 outside a limit it sits on.
pub(super) fn decimal_sum(a: f64, b: f64) -> f64 {
    /// The digits of `value` as a whole number, and how many of them follow the point.
    fn digits(value: f64) -> Option<(i128, u32)> {
        let text = value.to_string();
        let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
        Some((format!("{whole}{fraction}").parse().ok()?, u32::try_from(fraction.len()).ok()?))
    }
    let exact = || {
        let ((a, a_places), (b, b_places)) = (digits(a)?, digits(b)?);
        let places = a_places.max(b_places);
        let raise = |digits: i128, by: u32| digits.checked_mul(10_i128.checked_pow(by)?);
        let sum = raise(a, places - a_places)?.checked_add(raise(b, places - b_places)?)?;
        let width = places as usize + 1;
        let text = format!("{:0>width$}", sum.unsigned_abs());
        let (whole, fraction) = text.split_at(text.len() - places as usize);
        format!("{}{whole}.{fraction}", if sum < 0 { "-" } else { "" }).parse::<f64>().ok()
    };
    if a.is_finite() && b.is_finite() { exact().unwrap_or(a + b) } else { a + b }
}

#[cfg(test)]
mod tests {
    use std::hint::black_box;

    use super::*;
    use soliddraft_kernel_api::pmi::{At, MaterialCondition};

    fn diameter(tolerance: Tolerance, nominal: Option<f64>) -> PmiItem<u8> {
        PmiItem {
            id: "Hole diameter".into(),
            kind: PmiKind::Size {
                size: SizeKind::Diameter,
                features: vec![vec![1]],
                tolerance,
                nominal,
                through: true,
                thread: None,
            },
        }
    }

    fn position() -> PmiItem<u8> {
        PmiItem {
            id: "Bolt position".into(),
            kind: PmiKind::Gdt {
                characteristic: GdtCharacteristic::Position,
                tolerance: 1.25,
                diameter: true,
                material: MaterialCondition::Regardless,
                datums: ["A", "B", "C"].map(DatumRef::new).into(),
                features: vec![vec![3], vec![1, 2]],
            },
        }
    }

    fn axis<'a>(frame: DatumFrame<'a>, end: [f64; 2]) -> PositionMeasurement<'a> {
        PositionMeasurement {
            nominal_frame: ["A", "B", "C"],
            nominal_xy_mm: [10.0, 20.0],
            measured_frame: frame,
            axis_xy_mm: [[10.0, 20.0], end],
        }
    }

    #[test]
    fn asymmetric_size_limits_include_both_boundaries_without_slack() {
        let pmi = Pmi {
            items: vec![diameter(Tolerance::Deviation { lower: -0.05, upper: 0.1 }, Some(10.0))],
            ..Pmi::default()
        };
        for (measured, inside) in
            [(9.95_f64.next_down(), false), (9.95, true), (10.0, true), (10.1, true), (10.1_f64.next_up(), false)]
        {
            let found = face_status(
                &pmi,
                &1,
                |_, check| {
                    assert!(matches!(
                        check,
                        DimensionCheck::Cylinder { size: SizeKind::Diameter, member: 0, faces: [1] }
                    ));
                    Ok(DimensionMeasurement { measured_mm: measured, nominal_mm: None })
                },
                |_, _| unreachable!(),
            );
            let values = Comparison { measured_mm: measured, lower_mm: 9.95, upper_mm: 10.1 };
            let expected = if inside { Status::InTolerance(values) } else { Status::OutOfTolerance(values) };
            assert_eq!(found.contributors[0].status, expected);
        }
    }

    #[test]
    fn a_size_on_a_limit_is_inside_when_binary_addition_misses_the_decimal_limit() {
        // As decimals 8.1 + 0.2 is 8.3 and 8.3 - 0.2 is 8.1. Binary addition gives the
        // number below 8.3 and the number above 8.1.
        assert!(black_box(8.1_f64) + 0.2 < 8.3 && black_box(8.3_f64) - 0.2 > 8.1);
        for (nominal, lower, upper, measured) in [(8.1, 0.0, 0.2, 8.3), (8.3, -0.2, 0.0, 8.1)] {
            let pmi =
                Pmi { items: vec![diameter(Tolerance::Deviation { lower, upper }, Some(nominal))], ..Pmi::default() };
            let found = face_status(
                &pmi,
                &1,
                |_, _| Ok(DimensionMeasurement { measured_mm: measured, nominal_mm: None }),
                |_, _| unreachable!(),
            );
            let values = Comparison { measured_mm: measured, lower_mm: 8.1, upper_mm: 8.3 };
            assert_eq!(found.contributors[0].status, Status::InTolerance(values));
        }
    }

    #[test]
    fn a_position_on_the_edge_of_its_zone_is_inside_when_binary_subtraction_overshoots() {
        // The axis is 0.1 from its place, 30 against 29.9, so it reaches the edge of a
        // zone 0.2 across. Binary subtraction gives a little more than 0.1.
        assert!(2.0 * (black_box(30.0_f64) - 29.9) > 0.2);
        let mut item = position();
        let PmiKind::Gdt { tolerance, .. } = &mut item.kind else { unreachable!() };
        *tolerance = 0.2;
        let pmi = Pmi { items: vec![item], ..Pmi::default() };
        let found = face_status(
            &pmi,
            &2,
            |_, _| unreachable!(),
            |_, check| {
                Ok(PositionMeasurement {
                    nominal_frame: ["A", "B", "C"],
                    nominal_xy_mm: [25.0, 29.9],
                    measured_frame: check.frame,
                    axis_xy_mm: [[25.0, 30.0], [25.0, 30.0]],
                })
            },
        );
        let values = Comparison { measured_mm: 0.2, lower_mm: 0.0, upper_mm: 0.2 };
        assert_eq!(found.contributors[0].status, Status::InTolerance(values));
    }

    #[test]
    fn decimal_sums_are_the_decimal_answer_and_leave_other_numbers_alone() {
        for (a, b, sum) in
            [(8.1, 0.2, 8.3), (8.3, -0.2, 8.1), (30.0, -29.9, 0.1), (25.0, -25.0, 0.0), (-1.5, 0.25, -1.25)]
        {
            assert_eq!(decimal_sum(a, b), sum, "{a} + {b}");
        }
        // Numbers too long to add as digits, and those that are not numbers, add as before.
        assert_eq!(decimal_sum(1e300, 1e300), 2e300);
        assert!(decimal_sum(f64::NAN, 1.0).is_nan());
    }

    #[test]
    fn position_checks_both_axis_ends_for_the_selected_member_in_datum_order() {
        let pmi = Pmi { items: vec![position()], ..Pmi::default() };
        for (end, expected) in [
            ([10.125, 20.0], Status::InTolerance(Comparison { measured_mm: 0.25, lower_mm: 0.0, upper_mm: 1.25 })),
            ([10.375, 20.5], Status::InTolerance(Comparison { measured_mm: 1.25, lower_mm: 0.0, upper_mm: 1.25 })),
            ([10.75, 20.0], Status::OutOfTolerance(Comparison { measured_mm: 1.5, lower_mm: 0.0, upper_mm: 1.25 })),
        ] {
            let found = face_status(
                &pmi,
                &2,
                |_, _| unreachable!(),
                |_, check| {
                    assert_eq!((check.member, check.faces, check.frame), (1, &[1, 2][..], ["A", "B", "C"]));
                    let mut measurement = axis(check.frame, end);
                    if end[0] > 10.5 {
                        measurement.axis_xy_mm.swap(0, 1);
                    }
                    Ok(measurement)
                },
            );
            assert_eq!(
                found.contributors,
                [Contributor {
                    item_id: "Bolt position",
                    kind: CheckKind::Geometric(GdtCharacteristic::Position),
                    member: Some(1),
                    status: expected,
                }]
            );
        }
        let found = face_status(&pmi, &2, |_, _| unreachable!(), |_, _| Ok(axis(["A", "C", "B"], [10.0, 20.0])));
        assert_eq!(found.contributors[0].status, Status::Indeterminate(Indeterminate::DatumFrameMismatch));
    }

    #[test]
    fn width_uses_both_flats_without_treating_the_ends_as_width_faces() {
        let pmi = Pmi {
            items: vec![PmiItem {
                id: "Slot".into(),
                kind: PmiKind::Slot {
                    flats: [vec![1, 2], vec![3]],
                    ends: [vec![4], vec![5]],
                    tolerance: Tolerance::Limits { lower: 0.0, upper: 0.125 },
                },
            }],
            ..Pmi::default()
        };
        let width = face_status(
            &pmi,
            &2,
            |_, check| {
                let DimensionCheck::SlotWidth(flats) = check else { panic!("slot flat must request width") };
                assert_eq!(flats, &[vec![1, 2], vec![3]]);
                Ok(DimensionMeasurement { measured_mm: 6.125, nominal_mm: Some(6.0) })
            },
            |_, _| unreachable!(),
        );
        assert_eq!(width.contributors[0].kind, CheckKind::SlotWidth);
        assert_eq!(width.verdict(), Some(Verdict::InTolerance));
        let length = face_status(
            &pmi,
            &4,
            |_, check| {
                let DimensionCheck::SlotLength(ends) = check else { panic!("slot end must request length") };
                assert_eq!(ends, &[vec![4], vec![5]]);
                Err(Indeterminate::MissingMeasurement)
            },
            |_, _| unreachable!(),
        );
        assert_eq!(length.contributors[0].status, Status::Indeterminate(Indeterminate::MissingMeasurement));
    }

    #[test]
    fn unresolved_and_unsupported_controls_remain_visible_on_a_measured_face() {
        let mut flatness = position();
        flatness.id = "Flatness".into();
        let PmiKind::Gdt { characteristic, .. } = &mut flatness.kind else { unreachable!() };
        *characteristic = GdtCharacteristic::Flatness;
        let pmi = Pmi {
            items: vec![diameter(Tolerance::Symmetric { value: 0.25 }, Some(4.0)), position(), flatness],
            ..Pmi::default()
        };
        let evaluate = |measured_mm, refusal| {
            face_status(
                &pmi,
                &1,
                |_, _| Ok(DimensionMeasurement { measured_mm, nominal_mm: None }),
                |_, _| Err(refusal),
            )
        };
        let found = evaluate(4.0, Indeterminate::UnresolvedFace);
        assert_eq!(found.verdict(), Some(Verdict::Indeterminate));
        let [size, position, form] = found.contributors.as_slice() else { panic!("one result per control") };
        assert_eq!(size.item_id, "Hole diameter");
        assert!(matches!(size.status, Status::InTolerance(_)));
        assert_eq!(
            (position.item_id, position.status),
            ("Bolt position", Status::Indeterminate(Indeterminate::UnresolvedFace))
        );
        assert_eq!(
            (form.item_id, form.status),
            (
                "Flatness",
                Status::Indeterminate(Indeterminate::Unsupported(
                    "SolidDraft does not evaluate this geometric characteristic."
                ))
            )
        );
        let outside = evaluate(5.0, Indeterminate::UnresolvedDatum);
        assert_eq!(outside.verdict(), Some(Verdict::OutOfTolerance));
        assert_eq!(outside.contributors[1].status, Status::Indeterminate(Indeterminate::UnresolvedDatum));
        assert_eq!(Indeterminate::UnresolvedFace.message(), "A controlled face could not be resolved.");
    }

    #[test]
    fn basic_location_is_not_a_control_and_an_actual_size_is_not_its_own_nominal() {
        let anchor = |face| Anchor { feature: vec![face], at: At::Feature };
        let basic = PmiItem {
            id: "Basic".into(),
            kind: PmiKind::Location { from: anchor(1), to: anchor(2), tolerance: Tolerance::Basic, nominal: Some(3.0) },
        };
        let pmi = Pmi { items: vec![basic, diameter(Tolerance::Symmetric { value: 0.25 }, None)], ..Pmi::default() };
        let found = face_status(
            &pmi,
            &1,
            |_, _| Ok(DimensionMeasurement { measured_mm: 4.0, nominal_mm: None }),
            |_, _| unreachable!(),
        );
        assert_eq!(found.contributors.len(), 1);
        assert_eq!(found.contributors[0].status, Status::Indeterminate(Indeterminate::MissingNominal));
        assert_eq!(face_status(&pmi, &2, |_, _| unreachable!(), |_, _| unreachable!()).verdict(), None);
    }
}
