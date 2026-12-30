//! The Mate Controller: named positions of chosen mates' values, applied together as one
//! undo step. It is part of the timeline's motion track, which drives the same mates over
//! time ([`crate::timeline`]).
//!
//! It drives Distance and Angle mates, a Width by dimension or percentage, a Profile Center's
//! distance, and a Slot's or a Path's distance or percentage along it. A position stores one
//! value per driven mate, in millimetres, degrees or percent. Applying one sets those values
//! as Edit mate does, so a value that cannot be met is refused and changes nothing.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::AssemblyDocument;
use crate::mates::{Mate, MateEntry, MateId, MateRefusal, MateValue, SlotConstraint, WidthConstraint};
use crate::schema::Assembly;
use crate::timeline::MotionTrack;

/// One saved position: a value for each driven mate, in the controller's order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControllerPosition {
    /// Its name, unique in the controller.
    pub name: String,
    /// Millimetres, degrees or percent, one per driven mate.
    pub values: Vec<f64>,
}

/// What a mate's driven value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Driven {
    Length,
    Degrees,
    Percent,
}

fn driven(mate: &Mate) -> Option<Driven> {
    match mate {
        Mate::Angle { .. } => Some(Driven::Degrees),
        Mate::Width { constraint: WidthConstraint::Percent { .. }, .. }
        | Mate::Slot { constraint: SlotConstraint::Percent { .. }, .. }
        | Mate::Path { constraint: SlotConstraint::Percent { .. }, .. } => Some(Driven::Percent),
        m if m.expression().is_some() => Some(Driven::Length),
        _ => None,
    }
}

fn known(truth: &Assembly, id: MateId) -> Option<&Mate> {
    truth.mates.iter().filter_map(MateEntry::known).find(|m| m.id() == id)
}

/// The value a driven mate holds now.
fn value_of(truth: &Assembly, mate: &Mate) -> Result<f64, MateRefusal> {
    let name = mate.name();
    match (driven(mate), mate) {
        (Some(Driven::Degrees), Mate::Angle { degrees, .. }) => Ok(*degrees),
        (
            Some(Driven::Percent),
            Mate::Width { constraint: WidthConstraint::Percent { percent, .. }, .. }
            | Mate::Slot { constraint: SlotConstraint::Percent { percent, .. }, .. }
            | Mate::Path { constraint: SlotConstraint::Percent { percent, .. }, .. },
        ) => Ok(*percent),
        (Some(Driven::Length), m) => {
            let e = m.expression().expect("a driven length");
            if !e.references().is_empty() {
                return Err(MateRefusal::invalid(format!(
                    "{name} is driven by {}; the Mate Controller drives literal values",
                    e.text()
                )));
            }
            truth.values.length(e).map_err(|e| super::command::value_refusal(name, e))
        }
        _ => Err(MateRefusal::invalid(format!(
            "{name} is a {} mate; the Mate Controller drives distances, angles and positions along a slot or path",
            mate.kind()
        ))),
    }
}

/// A mate the Mate Controller and the timeline can drive ([`AssemblyDocument::drivable_mates`]).
#[derive(Clone, Debug, PartialEq)]
pub struct DrivableMate {
    /// The mate.
    pub id: MateId,
    /// Its name.
    pub name: String,
    /// The value it holds now.
    pub value: f64,
    /// What comes after the number: " mm", "°" or "%".
    pub unit: &'static str,
}

/// Signed degrees within half a turn that point where `degrees` does.
fn wrapped(degrees: f64) -> f64 {
    if degrees.abs() <= 180.0 { degrees } else { (degrees + 180.0).rem_euclid(360.0) - 180.0 }
}

/// The mate `id`, to change.
pub(crate) fn driven_mate(truth: &mut Assembly, id: MateId) -> Option<&mut Mate> {
    let is = |m: &MateEntry| m.known().is_some_and(|m| m.id() == id);
    // They are kept by id, those of a later version last.
    let at = truth.mates.partition_point(|m| m.known().is_some_and(|m| m.id() < id));
    let at = if truth.mates.get(at).is_some_and(is) { at } else { truth.mates.iter().position(is)? };
    match &mut truth.mates[at] {
        MateEntry::Known(m) => Some(m),
        _ => None,
    }
}

/// Whether the driven mate `id` takes degrees.
pub(crate) fn degrees_driven(truth: &Assembly, id: MateId) -> bool {
    known(truth, id).and_then(driven) == Some(Driven::Degrees)
}

/// Puts driven mates at `values`, for the caller to solve. Degrees may count any number of
/// turns; the mate keeps where they point.
pub(crate) fn drive(truth: &mut Assembly, values: &[(MateId, f64)]) -> Result<(), MateRefusal> {
    for &(id, value) in values {
        let mate = known(truth, id).ok_or_else(|| MateRefusal::invalid(format!("no mate with id {id}")))?;
        value_of(truth, mate)?;
        let name = mate.name();
        let value = match driven(mate) {
            _ if !value.is_finite() => return Err(MateRefusal::invalid(format!("{name} needs a finite value"))),
            Some(Driven::Degrees) => MateValue::Angle { degrees: wrapped(value) },
            Some(Driven::Percent) => {
                MateValue::Percent { percent: super::command::check_percent(value)?, flipped: mate.flipped() }
            }
            _ => {
                let distance = super::command::literal(&format!("{value} mm"))?;
                MateValue::Distance { distance, flipped: mate.flipped() }
            }
        };
        driven_mate(truth, id).expect("found above").set_value(&value);
    }
    Ok(())
}

/// Takes mates the assembly no longer holds off the motion track.
pub(crate) fn prune(truth: &mut Assembly) {
    let mates = truth.timeline.motion.iter().flat_map(|c| &c.mates);
    let gone: Vec<MateId> = mates.copied().filter(|id| known(truth, *id).is_none()).collect();
    for id in gone {
        forget(truth, id);
    }
}

/// Takes a deleted mate off the motion track, its positions and its keys.
pub(crate) fn forget(truth: &mut Assembly, id: MateId) {
    let Some(c) = truth.timeline.motion.as_mut() else { return };
    if let Some(i) = c.mates.iter().position(|m| *m == id) {
        c.mates.remove(i);
        for p in &mut c.positions {
            if i < p.values.len() {
                p.values.remove(i);
            }
        }
    }
    c.keys.retain(|k| k.mate != id);
    if c.mates.is_empty() {
        truth.timeline.motion = None;
    }
}

/// Puts a mate on the motion track when it is not there. Saved positions take its value now.
pub(crate) fn join(truth: &mut Assembly, id: MateId) -> Result<(), MateRefusal> {
    let mate = known(truth, id).ok_or_else(|| MateRefusal::invalid(format!("no mate with id {id}")))?;
    let now = value_of(truth, mate)?;
    let track = truth.timeline.motion.get_or_insert_default();
    if !track.mates.contains(&id) {
        track.mates.push(id);
        track.positions.iter_mut().for_each(|p| p.values.push(now));
    }
    Ok(())
}

fn controller(truth: &Assembly) -> Result<&MotionTrack, MateRefusal> {
    truth.timeline.motion.as_ref().ok_or_else(|| MateRefusal::invalid("the assembly has no Mate Controller"))
}

fn position<'a>(truth: &'a Assembly, name: &str) -> Result<&'a ControllerPosition, MateRefusal> {
    controller(truth)?
        .positions
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| MateRefusal::invalid(format!("the Mate Controller has no position named {name}")))
}

impl AssemblyDocument {
    /// The Mate Controller, when the assembly has one.
    pub fn mate_controller(&self) -> Option<&MotionTrack> {
        self.assembly().timeline.motion.as_ref()
    }

    /// The mates that can be driven, in order: those with a distance, an angle or a percentage of
    /// their own, which no value of the assembly drives.
    pub fn drivable_mates(&self) -> Vec<DrivableMate> {
        let truth = self.assembly();
        let mates = truth.mates.iter().filter_map(MateEntry::known);
        mates
            .filter_map(|mate| {
                let unit = match driven(mate)? {
                    Driven::Length => " mm",
                    Driven::Degrees => "°",
                    Driven::Percent => "%",
                };
                let value = value_of(truth, mate).ok()?;
                Some(DrivableMate { id: mate.id(), name: mate.name().to_owned(), value, unit })
            })
            .collect()
    }

    /// The names of the mates the controller drives, in order.
    pub fn controller_mates(&self) -> Vec<String> {
        let truth = self.assembly();
        let mates = truth.timeline.motion.iter().flat_map(|c| &c.mates);
        mates.filter_map(|id| known(truth, *id).map(|m| m.name().to_owned())).collect()
    }

    /// Chooses the mates the controller drives, as one undo step. Saved positions keep the
    /// values of mates still driven and take the current value of a newly driven one. A mate no
    /// longer driven loses its keys on the timeline. No mates removes the controller.
    pub fn set_controller_mates(&mut self, names: &[String]) -> Result<(), MateRefusal> {
        self.transact("Mate Controller", false, |_, truth| {
            let mut ids = Vec::new();
            let mut now = Vec::new();
            for name in names {
                let mate = truth
                    .mates
                    .iter()
                    .filter_map(MateEntry::known)
                    .find(|m| m.name() == name)
                    .ok_or_else(|| MateRefusal::invalid(format!("no mate named {name}")))?;
                if ids.contains(&mate.id()) {
                    return Err(MateRefusal::invalid(format!("{name} is named twice")));
                }
                now.push(value_of(truth, mate)?);
                ids.push(mate.id());
            }
            if ids.is_empty() {
                truth.timeline.motion = None;
                return Ok(());
            }
            let old = truth.timeline.motion.take().unwrap_or_default();
            let positions = old
                .positions
                .into_iter()
                .map(|p| {
                    let values = ids
                        .iter()
                        .zip(&now)
                        .map(|(id, v)| {
                            old.mates.iter().position(|m| m == id).and_then(|i| p.values.get(i)).unwrap_or(v)
                        })
                        .copied()
                        .collect();
                    ControllerPosition { name: p.name, values }
                })
                .collect();
            let mut keys = old.keys;
            keys.retain(|k| ids.contains(&k.mate));
            truth.timeline.motion = Some(MotionTrack { mates: ids, positions, keys });
            Ok(())
        })
    }

    /// Saves the driven mates' current values as a position, replacing one of that name.
    /// One undo step.
    pub fn save_controller_position(&mut self, name: &str) -> Result<(), MateRefusal> {
        let name = name.trim();
        if name.is_empty() {
            return Err(MateRefusal::invalid("a position needs a name"));
        }
        self.transact("Save position", false, |_, truth| {
            let ids = controller(truth)?.mates.clone();
            let values = ids
                .iter()
                .map(|id| {
                    let mate =
                        known(truth, *id).ok_or_else(|| MateRefusal::invalid(format!("no mate with id {}", id.0)))?;
                    value_of(truth, mate)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let c = truth.timeline.motion.as_mut().expect("checked");
            match c.positions.iter_mut().find(|p| p.name == name) {
                Some(p) => p.values = values,
                None => c.positions.push(ControllerPosition { name: name.to_owned(), values }),
            }
            Ok(())
        })
    }

    /// Removes a saved position. One undo step.
    pub fn delete_controller_position(&mut self, name: &str) -> Result<(), MateRefusal> {
        self.transact("Delete position", false, |_, truth| {
            position(truth, name)?;
            truth.timeline.motion.as_mut().expect("checked").positions.retain(|p| p.name != name);
            Ok(())
        })
    }

    /// Puts the driven mates at a saved position, as one undo step.
    pub fn apply_controller_position(&mut self, name: &str) -> Result<(), MateRefusal> {
        let values = position(self.assembly(), name)?.values.clone();
        self.apply_controller_values(&values)
    }

    /// Puts the driven mates at `values`, one per driven mate, as one undo step.
    pub fn apply_controller_values(&mut self, values: &[f64]) -> Result<(), MateRefusal> {
        let mates = controller(self.assembly())?.mates.clone();
        if values.len() != mates.len() || values.iter().any(|v| !v.is_finite()) {
            return Err(MateRefusal::invalid(format!(
                "the Mate Controller drives {} mates; give one finite value for each",
                mates.len()
            )));
        }
        let values: Vec<(MateId, f64)> = mates.into_iter().zip(values.iter().copied()).collect();
        self.transact("Edit mate", false, |_, truth| drive(truth, &values))
    }
}

/// The driven mates' values by name, for reports.
pub fn controller_values(doc: &AssemblyDocument) -> BTreeMap<String, f64> {
    let truth = doc.assembly();
    let mates = truth.timeline.motion.iter().flat_map(|c| &c.mates);
    mates
        .filter_map(|id| known(truth, *id))
        .filter_map(|m| Some((m.name().to_owned(), value_of(truth, m).ok()?)))
        .collect()
}
