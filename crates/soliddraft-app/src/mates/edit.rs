//! Changing a mate where it is listed: the Mate form opens on it with its values, shows what a
//! change does to the parts, and keeps it as one undo step.

use super::panel::{Draft, Family, SlotMode, WidthMode, between, degrees, invalid, length, percent, ratio, travel};
use crate::document::fmt_mm;
use soliddraft_assembly::{Assembly, Mate, MateEdit, MateId, MateRefusal, Mechanism, SlotConstraint, WidthConstraint};
use soliddraft_model::{Expression, ValueTable};

/// The mate the form is open on.
#[derive(Clone, Debug)]
pub(super) struct Editing {
    pub id: MateId,
    pub name: String,
    /// Turning its alignment over gives another answer.
    pub flips: bool,
    /// Its distance has another answer on the other side of a face.
    pub sided: bool,
    /// It has stops already, which can be moved and not taken away.
    pub stopped: bool,
}

/// Whether the form can change anything of `mate`.
pub(crate) fn editable(mate: &Mate) -> bool {
    Draft::of(mate).is_some_and(|draft| draft.settings().is_ok_and(|settings| !settings.is_empty()))
}

/// A distance as the box shows it, never negative, and whether it goes to the other side. The Mate
/// Controller can take a distance through zero.
fn shown(distance: &Expression, flipped: bool) -> (String, bool) {
    match ValueTable::default().length(distance) {
        Ok(length) if length < 0.0 => (format!("{} mm", -length), !flipped),
        _ => (distance.text().to_owned(), flipped),
    }
}

impl Draft {
    /// The form's fields as `mate` has them. None for a mate of a type the form has no fields for.
    pub(super) fn of(mate: &Mate) -> Option<Draft> {
        let mut d = Draft::default();
        d.alignment = mate.alignment().unwrap_or(d.alignment);
        let mut along = |constraint: &SlotConstraint| match constraint {
            SlotConstraint::Free => d.slot_mode = SlotMode::Free,
            SlotConstraint::Center => d.slot_mode = SlotMode::Center,
            SlotConstraint::Distance { distance, flipped } => {
                d.slot_mode = SlotMode::Distance;
                (d.distance, d.flipped) = (distance.text().to_owned(), *flipped);
            }
            SlotConstraint::Percent { percent, flipped } => {
                d.slot_mode = SlotMode::Percent;
                (d.percent, d.flipped) = (percent.to_string(), *flipped);
            }
        };
        d.family = match mate {
            Mate::Angle { degrees, .. } => {
                d.distance = degrees.to_string();
                Family::Angle
            }
            Mate::LimitAngle { min_degrees, max_degrees, .. } => {
                (d.min, d.max) = (min_degrees.to_string(), max_degrees.to_string());
                Family::LimitAngle
            }
            Mate::Hinge { plane_alignment, angle_limits, .. } => {
                let [min, max] = angle_limits.unwrap_or([-30.0, 30.0]);
                (d.min, d.max) = (min.to_string(), max.to_string());
                (d.hinge_limits, d.plane_alignment) = (angle_limits.is_some(), *plane_alignment);
                Family::Hinge
            }
            Mate::Distance { distance, flipped, .. } => {
                (d.distance, d.flipped) = shown(distance, *flipped);
                Family::Distance
            }
            Mate::LimitDistance { min, max, flipped, .. } => {
                (d.min, d.max, d.flipped) = (min.text().to_owned(), max.text().to_owned(), *flipped);
                Family::LimitDistance
            }
            Mate::ProfileCenter { distance, flipped, lock_rotation, .. } => {
                (d.distance, d.flipped) = shown(distance, *flipped);
                d.lock_rotation = lock_rotation.is_some();
                Family::ProfileCenter
            }
            Mate::Width { constraint, .. } => {
                match constraint {
                    WidthConstraint::Free => d.width_mode = WidthMode::Free,
                    WidthConstraint::Centered => d.width_mode = WidthMode::Centered,
                    WidthConstraint::Dimension { distance, flipped } => {
                        d.width_mode = WidthMode::Dimension;
                        (d.distance, d.flipped) = (distance.text().to_owned(), *flipped);
                    }
                    WidthConstraint::Percent { percent, flipped } => {
                        d.width_mode = WidthMode::Percent;
                        (d.percent, d.flipped) = (percent.to_string(), *flipped);
                    }
                }
                Family::Width
            }
            Mate::Slot { constraint, lock_rotation, .. } => {
                along(constraint);
                d.lock_rotation = lock_rotation.is_some();
                Family::Slot
            }
            Mate::Path { constraint, .. } => {
                along(constraint);
                Family::Path
            }
            Mate::LinearCoupler { ratio, reverse, .. } => {
                [d.ratio_a, d.ratio_b] = ratio.map(|part| part.to_string());
                d.reverse = *reverse;
                Family::LinearCoupler
            }
            Mate::Mechanical { mechanism, factor, reverse, .. } => {
                d.reverse = *reverse;
                match mechanism {
                    Mechanism::Gear => {
                        [d.ratio_a, d.ratio_b] = factor.map(|part| part.to_string());
                        Family::Gear
                    }
                    Mechanism::RackAndPinion | Mechanism::Screw => {
                        d.travel = factor[0].to_string();
                        if *mechanism == Mechanism::Screw { Family::Screw } else { Family::RackAndPinion }
                    }
                    Mechanism::UniversalJoint => return None,
                }
            }
            Mate::Concentric { lock_rotation, alignment: Some(_), .. } => {
                d.lock_rotation = lock_rotation.is_some();
                Family::Concentric
            }
            Mate::Coincident { .. } => Family::Coincident,
            Mate::Parallel { .. } => Family::Parallel,
            Mate::Tangent { .. } => Family::Tangent,
            Mate::Symmetric { .. } => Family::Symmetric,
            Mate::Concentric { .. }
            | Mate::Perpendicular { .. }
            | Mate::Lock { .. }
            | Mate::Cam { .. }
            | Mate::Origin { .. } => return None,
        };
        d.editing = Some(Editing {
            id: mate.id(),
            name: mate.name().to_owned(),
            flips: mate.alignment().is_some() && mate.flips(),
            sided: mate.sided(),
            stopped: d.hinge_limits,
        });
        Some(d)
    }

    /// Everything the form sets of the mate it is open on.
    fn settings(&self) -> Result<Vec<MateEdit>, MateRefusal> {
        let mut all = Vec::new();
        // The side comes first: a negative distance goes to the other one.
        if self.sided() {
            all.push(MateEdit::Flipped(self.flipped));
        }
        match self.family {
            Family::Angle => all.push(MateEdit::Degrees(degrees(&self.distance, "the angle")?)),
            Family::LimitAngle => all.push(MateEdit::AngleLimits(between(self, "each limit of the angle")?)),
            Family::Hinge => {
                all.push(MateEdit::PlaneAlignment(self.plane_alignment));
                if self.hinge_limits {
                    all.push(MateEdit::AngleLimits(between(self, "each stop of the hinge")?));
                }
            }
            Family::Distance | Family::ProfileCenter => all.push(MateEdit::Expression(length(&self.distance))),
            Family::LimitDistance => {
                all.extend([MateEdit::Min(length(&self.min)), MateEdit::Max(length(&self.max))]);
            }
            Family::Width | Family::Slot | Family::Path => {
                let (distance, share) = match self.family {
                    Family::Width => (self.width_mode == WidthMode::Dimension, self.width_mode == WidthMode::Percent),
                    _ => (self.slot_mode == SlotMode::Distance, self.slot_mode == SlotMode::Percent),
                };
                if distance || share {
                    all.push(MateEdit::Flipped(self.flipped));
                }
                if distance {
                    all.push(MateEdit::Expression(length(&self.distance)));
                } else if share {
                    all.push(MateEdit::Percent(percent(self).map_err(invalid)?));
                }
            }
            Family::Gear | Family::LinearCoupler => {
                let ratio = ratio(self).map_err(invalid)?;
                all.extend([MateEdit::Ratio(ratio), MateEdit::Reverse(self.reverse)]);
            }
            Family::RackAndPinion | Family::Screw => {
                all.extend([MateEdit::Pitch(travel(self)?), MateEdit::Reverse(self.reverse)]);
            }
            Family::UniversalJoint
            | Family::Coincident
            | Family::Parallel
            | Family::Perpendicular
            | Family::Lock
            | Family::Concentric
            | Family::Tangent
            | Family::Symmetric
            | Family::Cam => {}
        }
        if self.flips() {
            all.push(MateEdit::Alignment(self.alignment));
        }
        if matches!(self.family, Family::Concentric | Family::ProfileCenter | Family::Slot) {
            all.push(MateEdit::LockRotation(self.lock_rotation));
        }
        Ok(all)
    }

    /// What the form changes of `mate`, the one it is open on.
    pub(super) fn changes(&self, mate: &Mate) -> Result<Vec<(String, MateEdit)>, MateRefusal> {
        let now = Draft::of(mate).map(|draft| draft.settings()).transpose()?.unwrap_or_default();
        let wanted = self.settings()?;
        // A distance is kept with its side.
        let moved = wanted.iter().any(|edit| {
            matches!(edit, MateEdit::Expression(_) | MateEdit::Min(_) | MateEdit::Max(_)) && !now.contains(edit)
        });
        let changed = |edit: &MateEdit| !now.contains(edit) || moved && matches!(edit, MateEdit::Flipped(_));
        Ok(wanted.into_iter().filter(changed).map(|edit| (mate.name().to_owned(), edit)).collect())
    }
}

/// What `mate` holds, for its row in the tree: "30 mm", "0 to 10 mm" or "45°".
pub(crate) fn value(truth: &Assembly, mate: &Mate) -> Option<String> {
    let mm = |distance: &Expression| truth.values.length(distance).ok().map(|mm| fmt_mm(mm.abs()));
    let along = |constraint: &SlotConstraint| match constraint {
        SlotConstraint::Distance { distance, .. } => Some(format!("{} mm", mm(distance)?)),
        SlotConstraint::Percent { percent, .. } => Some(format!("{percent}%")),
        SlotConstraint::Free | SlotConstraint::Center => None,
    };
    match mate {
        Mate::Distance { distance, .. } | Mate::ProfileCenter { distance, .. } => Some(format!("{} mm", mm(distance)?)),
        Mate::LimitDistance { min, max, .. } => {
            let ends = [min, max].map(|end| truth.values.length(end).ok().map(fmt_mm));
            let [Some(min), Some(max)] = ends else { return None };
            Some(format!("{min} to {max} mm"))
        }
        Mate::Angle { degrees, .. } => Some(format!("{degrees}°")),
        Mate::LimitAngle { min_degrees, max_degrees, .. } => Some(format!("{min_degrees}° to {max_degrees}°")),
        Mate::Hinge { angle_limits: Some([min, max]), .. } => Some(format!("{min}° to {max}°")),
        Mate::Width { constraint, .. } => match constraint {
            WidthConstraint::Dimension { distance, .. } => Some(format!("{} mm", mm(distance)?)),
            WidthConstraint::Percent { percent, .. } => Some(format!("{percent}%")),
            WidthConstraint::Free | WidthConstraint::Centered => None,
        },
        Mate::Slot { constraint, .. } | Mate::Path { constraint, .. } => along(constraint),
        Mate::LinearCoupler { ratio: [a, b], .. }
        | Mate::Mechanical { mechanism: Mechanism::Gear, factor: [a, b], .. } => Some(format!("{a} : {b}")),
        Mate::Mechanical { mechanism: Mechanism::RackAndPinion | Mechanism::Screw, factor, .. } => {
            Some(format!("{} mm per turn", factor[0]))
        }
        _ => None,
    }
}
