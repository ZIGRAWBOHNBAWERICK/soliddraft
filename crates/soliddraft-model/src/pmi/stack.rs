//! Signed linear worst-case stacks of explicitly selected dimensions, in millimetres.
//!
//! For independent limits, the minimum (maximum) is the sum of each link's signed
//! minimum (maximum). Subtracting a dimension swaps its endpoints. The caller
//! supplies the path and directions; this calculation does not resolve geometry.
//!
//! [`Document::pmi_stack`] stacks controls of the part by name, each at the value the
//! part measures for it. A control without numeric limits, or one that does not apply,
//! gives a reason that names it and no total: nothing is estimated in its place.

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::pmi::{PmiItem, PmiKind};
use thiserror::Error;

use super::PmiRow;
use crate::document::Document;

/// The way a dimension runs along the stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StackDirection {
    /// Added: the dimension runs the way the stack does.
    Forward,
    /// Subtracted: the dimension runs against the stack, so its limits swap ends.
    Reverse,
}

/// One selected control in a stack.
pub struct StackLink<'a, F> {
    /// The control.
    pub item: &'a PmiItem<F>,
    /// The way its dimension runs along the stack.
    pub direction: StackDirection,
    /// Checked, unsigned nominal for the selected control. `None` means it could
    /// not be resolved; the stack does not substitute an item value or assume zero.
    pub nominal_mm: Option<f64>,
}

/// A signed value and its worst-case bounds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct StackRange {
    /// The value at nominal.
    pub nominal_mm: f64,
    /// The least it can be.
    pub min_mm: f64,
    /// The most it can be.
    pub max_mm: f64,
}

impl StackRange {
    fn from_deviations(nominal_mm: f64, lower_mm: f64, upper_mm: f64) -> Option<Self> {
        let min_mm = nominal_mm + lower_mm;
        let max_mm = nominal_mm + upper_mm;
        (nominal_mm.is_finite() && min_mm.is_finite() && max_mm.is_finite()).then_some(Self {
            nominal_mm,
            min_mm,
            max_mm,
        })
    }
}

/// What one control adds to a stack, signed.
#[derive(Debug, PartialEq)]
pub struct StackContribution<'a> {
    /// The control's name.
    pub item_id: &'a str,
    /// Its signed value and bounds.
    pub range: StackRange,
}

/// A stack's total and what each control adds to it.
#[derive(Debug, PartialEq)]
pub struct StackResult<'a> {
    /// The total.
    pub range: StackRange,
    /// Signed contributions in input order.
    pub contributions: Vec<StackContribution<'a>>,
}

/// Why a stack has no total.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum StackError {
    /// Nothing was selected.
    #[error("no dimensions selected")]
    Empty,
    /// One control cannot be stacked.
    #[error("stack link {index}: {reason}")]
    Link {
        /// Zero-based index into the selected links.
        index: usize,
        /// What is wrong with it.
        reason: StackLinkError,
    },
    /// The sums overflowed.
    #[error("stack totals are not finite")]
    NonFiniteTotal,
}

/// Why one control cannot be stacked.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum StackLinkError {
    /// It is not a size on one feature or a distance.
    #[error("control is not a single linear dimension")]
    Unsupported,
    /// It has no value on the part.
    #[error("nominal is missing")]
    MissingNominal,
    /// Its value is negative or not a number.
    #[error("nominal must be finite and non-negative")]
    InvalidNominal,
    /// It has no limits given as numbers.
    #[error("numeric tolerance limits are missing")]
    MissingLimits,
    /// Its limits are out of order or not numbers.
    #[error("tolerance deviations must be finite and ordered")]
    InvalidLimits,
    /// Its bounds overflowed.
    #[error("signed bounds are not finite")]
    NonFiniteRange,
}

/// What one control of the part adds to a stack.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PartStackLine {
    /// The control's name.
    pub name: String,
    /// The way it was stacked.
    pub direction: StackDirection,
    /// Its signed value at nominal: the part's own measure, negative when subtracted.
    pub nominal_mm: f64,
    /// The least it adds.
    pub min_mm: f64,
    /// The most it adds.
    pub max_mm: f64,
}

/// A stack of the part's own controls.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PartStack {
    /// What each control adds, in the order picked.
    pub contributions: Vec<PartStackLine>,
    /// The sum: the nominals, the least and the most.
    pub total: StackRange,
}

impl Document {
    /// The signed worst-case stack of the controls picked by name, in the order picked.
    /// Each stands at the value the part measures for it, with its own numeric limits.
    /// The error is the reason there is no total, naming the control that prevents it: a
    /// control without numeric limits or without a value is never estimated.
    pub fn pmi_stack(&self, picks: &[(String, StackDirection)]) -> Result<PartStack, String> {
        stack_rows(&self.pmi_rows(), picks)
    }
}

/// [`Document::pmi_stack`] over rows already listed, for a caller that keeps them.
pub fn stack_rows(rows: &[PmiRow], picks: &[(String, StackDirection)]) -> Result<PartStack, String> {
    let mut picked = Vec::with_capacity(picks.len());
    for (name, direction) in picks {
        let row = rows
            .iter()
            .find(|row| row.item.id == *name)
            .ok_or_else(|| format!("The part has no item named `{name}`."))?;
        picked.push((row, *direction));
    }
    let links: Vec<StackLink<'_, _>> = picked
        .iter()
        .map(|(row, direction)| StackLink {
            item: &row.item,
            direction: *direction,
            // The part's own measure, and only while the control applies.
            nominal_mm: row.applies().then(|| row.measured.first().copied()).flatten(),
        })
        .collect();
    let result = signed_worst_case(&links).map_err(|error| match error {
        StackError::Empty => "Pick the dimensions to stack.".to_owned(),
        StackError::NonFiniteTotal => "The stack's total is not a number that can be shown.".to_owned(),
        StackError::Link { index, reason } => {
            let (row, _) = picked[index];
            let name = &row.item.id;
            match reason {
                StackLinkError::Unsupported => {
                    format!("{name} is not one linear dimension. A stack takes a size on one feature or a distance.")
                }
                StackLinkError::MissingNominal => match &row.problem {
                    Some(problem) => format!("{name} does not apply to the part as it is: {problem}"),
                    None => format!("{name} has no value on the part as it is, so there is nothing to stack."),
                },
                StackLinkError::MissingLimits => format!(
                    "{name} has no limits given as numbers, so the stack has no total. Give it limits: none is \
                         assumed."
                ),
                StackLinkError::InvalidNominal => format!("{name} has no usable value on the part."),
                StackLinkError::InvalidLimits => format!("{name}: its limits are out of order."),
                StackLinkError::NonFiniteRange => format!("{name}: its bounds are not numbers that can be shown."),
            }
        }
    })?;
    Ok(PartStack {
        contributions: result
            .contributions
            .iter()
            .zip(picks)
            .map(|(line, (name, direction))| PartStackLine {
                name: name.clone(),
                direction: *direction,
                nominal_mm: line.range.nominal_mm,
                min_mm: line.range.min_mm,
                max_mm: line.range.max_mm,
            })
            .collect(),
        total: result.range,
    })
}

/// Calculate the nominal and worst-case bounds. Any unknown or unsupported link
/// prevents a numerical result. Only explicit numeric tolerances are used.
pub fn signed_worst_case<'a, F>(links: &[StackLink<'a, F>]) -> Result<StackResult<'a>, StackError> {
    if links.is_empty() {
        return Err(StackError::Empty);
    }

    // Sum deviations separately so small tolerances survive cancellation of nominal lengths.
    let (mut nominal_mm, mut lower_mm, mut upper_mm) = (0.0, 0.0, 0.0);
    let mut contributions = Vec::with_capacity(links.len());
    for (index, link) in links.iter().enumerate() {
        let error = |reason| StackError::Link { index, reason };
        let tolerance = match &link.item.kind {
            PmiKind::Size { features, tolerance, .. } if features.len() == 1 => tolerance,
            PmiKind::Location { tolerance, .. } => tolerance,
            _ => return Err(error(StackLinkError::Unsupported)),
        };
        let nominal = link.nominal_mm.ok_or_else(|| error(StackLinkError::MissingNominal))?;
        if !nominal.is_finite() || nominal < 0.0 {
            return Err(error(StackLinkError::InvalidNominal));
        }
        let (upper, lower) = tolerance.deviations().ok_or_else(|| error(StackLinkError::MissingLimits))?;
        if !lower.is_finite() || !upper.is_finite() || lower > upper {
            return Err(error(StackLinkError::InvalidLimits));
        }
        let (nominal, lower, upper) = match link.direction {
            StackDirection::Forward => (nominal, lower, upper),
            StackDirection::Reverse => (-nominal, -upper, -lower),
        };
        let range =
            StackRange::from_deviations(nominal, lower, upper).ok_or_else(|| error(StackLinkError::NonFiniteRange))?;
        contributions.push(StackContribution { item_id: &link.item.id, range });
        nominal_mm += nominal;
        lower_mm += lower;
        upper_mm += upper;
    }
    let range = StackRange::from_deviations(nominal_mm, lower_mm, upper_mm).ok_or(StackError::NonFiniteTotal)?;
    Ok(StackResult { range, contributions })
}

#[cfg(test)]
mod tests {
    use super::*;
    use soliddraft_kernel_api::pmi::{Anchor, At, Tolerance};

    fn distance(id: &str, nominal: f64, tolerance: Tolerance) -> PmiItem<u8> {
        PmiItem {
            id: id.into(),
            kind: PmiKind::Location {
                from: Anchor { feature: vec![1], at: At::Feature },
                to: Anchor { feature: vec![2], at: At::Feature },
                tolerance,
                nominal: Some(nominal),
            },
        }
    }

    fn range(nominal_mm: f64, min_mm: f64, max_mm: f64) -> StackRange {
        StackRange { nominal_mm, min_mm, max_mm }
    }

    #[test]
    fn flange_and_plate_clearance_matches_hand_calculation() {
        let opening = distance("opening", 40.0, Tolerance::Limits { lower: -0.125, upper: 0.25 });
        let flange = distance("flange", 12.0, Tolerance::Deviation { lower: -0.25, upper: 0.125 });
        let plate = distance("plate", 20.0, Tolerance::Deviation { lower: -0.5, upper: 0.25 });
        let forward = StackDirection::Forward;
        let reverse = StackDirection::Reverse;
        let mut links = [
            StackLink { item: &opening, direction: forward, nominal_mm: Some(40.0) },
            StackLink { item: &flange, direction: reverse, nominal_mm: Some(12.0) },
            StackLink { item: &plate, direction: reverse, nominal_mm: Some(20.0) },
        ];
        let clearance = signed_worst_case(&links).unwrap();
        // 40 - 12 - 20; min = 39.875 - 12.125 - 20.25; max = 40.25 - 11.75 - 19.5.
        assert_eq!(clearance.range, range(8.0, 7.5, 9.0));
        assert_eq!(
            clearance.contributions,
            [
                StackContribution { item_id: "opening", range: range(40.0, 39.875, 40.25) },
                StackContribution { item_id: "flange", range: range(-12.0, -12.125, -11.75) },
                StackContribution { item_id: "plate", range: range(-20.0, -20.25, -19.5) },
            ]
        );

        links[0].direction = reverse;
        links[1].direction = forward;
        links[2].direction = forward;
        assert_eq!(signed_worst_case(&links).unwrap().range, range(-8.0, -9.0, -7.5));
    }

    #[test]
    fn a_missing_limit_refuses_the_whole_stack() {
        let opening = distance("opening", 40.0, Tolerance::Symmetric { value: 0.25 });
        let plate = distance("plate", 20.0, Tolerance::None);
        let links = [
            StackLink { item: &opening, direction: StackDirection::Forward, nominal_mm: Some(40.0) },
            StackLink { item: &plate, direction: StackDirection::Reverse, nominal_mm: Some(20.0) },
        ];
        assert_eq!(
            signed_worst_case(&links),
            Err(StackError::Link { index: 1, reason: StackLinkError::MissingLimits })
        );
    }

    #[test]
    fn unresolved_nominal_is_not_replaced_by_stored_value() {
        let plate = distance("plate", 20.0, Tolerance::Symmetric { value: 0.25 });
        let link = StackLink { item: &plate, direction: StackDirection::Reverse, nominal_mm: None };
        assert_eq!(
            signed_worst_case(&[link]),
            Err(StackError::Link { index: 0, reason: StackLinkError::MissingNominal })
        );
    }

    #[test]
    fn a_multi_dimension_control_is_not_a_single_stack_link() {
        let slot = PmiItem {
            id: "slot".into(),
            kind: PmiKind::Slot {
                flats: [vec![1], vec![2]],
                ends: [vec![3], vec![4]],
                tolerance: Tolerance::Symmetric { value: 0.25 },
            },
        };
        let link = StackLink { item: &slot, direction: StackDirection::Forward, nominal_mm: Some(20.0) };
        assert_eq!(signed_worst_case(&[link]), Err(StackError::Link { index: 0, reason: StackLinkError::Unsupported }));
    }

    #[test]
    fn unilateral_size_limits_can_exclude_nominal() {
        let bore = PmiItem {
            id: "bore".into(),
            kind: PmiKind::Size {
                size: soliddraft_kernel_api::pmi::SizeKind::Diameter,
                features: vec![vec![1]],
                tolerance: Tolerance::Deviation { lower: 0.125, upper: 0.25 },
                through: true,
                thread: None,
                nominal: None,
            },
        };
        let link = StackLink { item: &bore, direction: StackDirection::Reverse, nominal_mm: Some(10.0) };
        assert_eq!(signed_worst_case(&[link]).unwrap().range, range(-10.0, -10.25, -10.125));
    }

    #[test]
    fn invalid_limits_refuse_a_range() {
        for tolerance in
            [Tolerance::Limits { lower: 0.25, upper: -0.25 }, Tolerance::Deviation { lower: f64::NAN, upper: 0.25 }]
        {
            let plate = distance("plate", 20.0, tolerance);
            let link = StackLink { item: &plate, direction: StackDirection::Reverse, nominal_mm: Some(20.0) };
            assert_eq!(
                signed_worst_case(&[link]),
                Err(StackError::Link { index: 0, reason: StackLinkError::InvalidLimits })
            );
        }
    }

    #[test]
    fn cancelling_nominals_do_not_cancel_small_tolerances() {
        let opening = distance("opening", 1.0, Tolerance::Symmetric { value: 2.0_f64.powi(-60) });
        let plate = distance("plate", 1.0, Tolerance::Symmetric { value: 2.0_f64.powi(-61) });
        let links = [
            StackLink { item: &opening, direction: StackDirection::Forward, nominal_mm: Some(1.0) },
            StackLink { item: &plate, direction: StackDirection::Reverse, nominal_mm: Some(1.0) },
        ];
        let limit = 3.0 * 2.0_f64.powi(-61);
        assert_eq!(signed_worst_case(&links).unwrap().range, range(0.0, -limit, limit));
    }
}
