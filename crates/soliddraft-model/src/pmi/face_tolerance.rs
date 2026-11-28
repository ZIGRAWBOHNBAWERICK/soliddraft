//! How one face of the body stands under the tolerances that name it.
//!
//! Each control on the face is compared with a design size the part states apart from the
//! body: the item's own, or a basic dimension between the same faces. The body never
//! supplies its own target, so a control with no stated design size is not determined, and
//! neither is one whose faces, datums or kind cannot be evaluated. This compares the model
//! with its own requirements. It says nothing about a made part.

use serde::Serialize;
use soliddraft_kernel_api::pmi::{GdtCharacteristic, PmiKind, SizeKind};
use soliddraft_kernel_api::{BodyId, FaceId};

use super::status::{
    self, CheckKind, DimensionCheck, DimensionMeasurement, Indeterminate, PositionCheck, PositionMeasurement, Status,
    Verdict,
};
use super::status_input::{DimensionInput, InputProblem, StatusInput};
use crate::{Document, FaceRef};

/// How a control stands, or a face under all its controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The model is inside the limits.
    InTolerance,
    /// The model is outside the limits.
    OutOfTolerance,
    /// The comparison could not be made.
    NotDetermined,
}

impl Outcome {
    /// The outcome in words.
    pub fn label(self) -> &'static str {
        match self {
            Outcome::InTolerance => "In tolerance",
            Outcome::OutOfTolerance => "Out of tolerance",
            Outcome::NotDetermined => "Not determined",
        }
    }
}

/// One control on a face.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ControlStatus {
    /// The item's name.
    pub item: String,
    /// What is compared, such as `Diameter`, `Slot width` or `Position`.
    pub what: String,
    /// Which feature of the item, counted from 1, for an item on several features.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member: Option<usize>,
    /// How the control stands.
    pub outcome: Outcome,
    /// The value on the model in millimetres. For a position it is the diameter of the
    /// smallest zone about the design position that holds the feature's axis.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub measured_mm: Option<f64>,
    /// The lower limit in millimetres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lower_mm: Option<f64>,
    /// The upper limit in millimetres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upper_mm: Option<f64>,
    /// Why the control is not determined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ControlStatus {
    /// The control in a line: `Boss diameter, Diameter: In tolerance, 16 in 15.9 to 16.1 mm`.
    pub fn summary(&self) -> String {
        use soliddraft_kernel_api::pmi::length_text;

        let mut text = format!("{}, {}", self.item, self.what);
        if let Some(member) = self.member {
            text.push_str(&format!(" {member}"));
        }
        text.push_str(&format!(": {}", self.outcome.label()));
        if let (Some(measured), Some(lower), Some(upper)) = (self.measured_mm, self.lower_mm, self.upper_mm) {
            text.push_str(&format!(
                ", {} in {} to {} mm",
                length_text(measured),
                length_text(lower),
                length_text(upper)
            ));
        }
        text
    }
}

/// A face under every tolerance that names it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct FaceTolerance {
    /// The worst of the controls: out of tolerance before not determined before in
    /// tolerance. `None` when no tolerance names the face, which is not a pass.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    /// Each control, in the part's order.
    pub controls: Vec<ControlStatus>,
}

fn what(kind: CheckKind) -> String {
    match kind {
        CheckKind::Cylinder(SizeKind::Diameter) => "Diameter".to_owned(),
        CheckKind::Cylinder(SizeKind::Radius) => "Radius".to_owned(),
        CheckKind::Location => "Distance".to_owned(),
        CheckKind::SlotLength => "Slot length".to_owned(),
        CheckKind::SlotWidth => "Slot width".to_owned(),
        CheckKind::Width => "Width".to_owned(),
        CheckKind::EdgeBreak => "Edge break".to_owned(),
        CheckKind::Geometric(characteristic) => characteristic.name().to_owned(),
    }
}

fn refusal(problem: InputProblem) -> Indeterminate {
    match problem {
        InputProblem::UnresolvedFace => Indeterminate::UnresolvedFace,
        InputProblem::UnresolvedDatum => Indeterminate::UnresolvedDatum,
        InputProblem::MissingMeasurement => Indeterminate::MissingMeasurement,
        InputProblem::MissingNominal => Indeterminate::MissingNominal,
        InputProblem::AmbiguousNominal => {
            Indeterminate::Unsupported("Two basic dimensions give this feature different design sizes.")
        }
        InputProblem::UnsupportedPosition => Indeterminate::Unsupported(
            "SolidDraft evaluates position for a cylinder square to a flat primary datum, from two more flat datums.",
        ),
        InputProblem::UnsupportedWidth => {
            Indeterminate::Unsupported("SolidDraft evaluates a width between two opposed flat faces.")
        }
    }
}

/// Why a control is not determined, in the user's words, with what would determine it.
fn reason(why: Indeterminate, kind: CheckKind) -> String {
    match why {
        Indeterminate::MissingNominal => match kind {
            CheckKind::Geometric(GdtCharacteristic::Position) => {
                "No design position is stated. Add a basic distance with its design size from each locating datum to the feature."
                    .to_owned()
            }
            _ => "No design size is stated. Give the item its design size, or add a basic dimension with one between the same faces."
                .to_owned(),
        },
        other => other.message().to_owned(),
    }
}

impl Document {
    /// The body a face belongs to.
    fn body_with_face(&self, face: FaceId) -> Option<BodyId> {
        self.live_bodies()
            .into_iter()
            .map(|(_, body)| body)
            .find(|body| self.view_of(*body).is_ok_and(|topology| topology.faces.iter().any(|f| f.id == face)))
    }

    /// How `face` stands under every tolerance of the part that names it: each control
    /// on its own, and the worst of them. A face no tolerance names has no outcome.
    pub fn face_tolerance(&self, face: FaceId) -> FaceTolerance {
        let Some(body) = self.body_with_face(face) else { return FaceTolerance::default() };
        let inputs = StatusInput::new(self, body);
        // An item names its faces by reference. Every reference that is this face now
        // is looked up, so a face cut in two still reads its controls.
        let mut names: Vec<FaceRef> = Vec::new();
        for item in &self.pmi().items {
            let _ = item.try_map(|reference| {
                if !names.contains(reference) && self.resolve_face(reference, body).is_ok_and(|id| id == face) {
                    names.push(reference.clone());
                }
                Ok::<_, ()>(())
            });
        }
        // The provider has already taken the item's own design size where it states one.
        let dimension = |input: Result<DimensionInput, InputProblem>| -> Result<DimensionMeasurement, Indeterminate> {
            let input = input.map_err(refusal)?;
            Ok(DimensionMeasurement { measured_mm: input.measured_mm, nominal_mm: Some(input.nominal_mm) })
        };
        let mut controls: Vec<ControlStatus> = Vec::new();
        let mut worst: Option<Verdict> = None;
        for name in &names {
            let found = status::face_status(
                self.pmi(),
                name,
                |item, request| match request {
                    DimensionCheck::Cylinder { size, faces, .. } => {
                        let stated = match &item.kind {
                            PmiKind::Size { nominal, .. } => *nominal,
                            _ => None,
                        };
                        dimension(inputs.cylinder(size, faces, stated))
                    }
                    DimensionCheck::Location { from, to } => {
                        let stated = match &item.kind {
                            PmiKind::Location { nominal, .. } => *nominal,
                            _ => None,
                        };
                        dimension(inputs.distance(from, to, stated))
                    }
                    DimensionCheck::SlotLength(ends) => dimension(inputs.slot(ends, false)),
                    DimensionCheck::SlotWidth(flats) => dimension(inputs.slot(flats, true)),
                    DimensionCheck::Width(flats) => dimension(inputs.width(flats)),
                },
                |_, check: PositionCheck<'_, FaceRef>| -> Result<PositionMeasurement<'_>, Indeterminate> {
                    let input = inputs.position(check.faces, check.frame).map_err(refusal)?;
                    // The axis is square to the primary datum, so both its ends lie at the
                    // same distances from the other two.
                    Ok(PositionMeasurement {
                        nominal_frame: check.frame,
                        nominal_xy_mm: input.basic_distances_mm,
                        measured_frame: check.frame,
                        axis_xy_mm: [input.measured_distances_mm; 2],
                    })
                },
            );
            worst = worst.max(found.verdict());
            for control in found.contributors {
                let member = control.member.map(|index| index + 1);
                let item = control.item_id.to_owned();
                let label = what(control.kind);
                if controls.iter().any(|seen| seen.item == item && seen.what == label && seen.member == member) {
                    continue;
                }
                let (outcome, values, why) = match control.status {
                    Status::InTolerance(values) => (Outcome::InTolerance, Some(values), None),
                    Status::OutOfTolerance(values) => (Outcome::OutOfTolerance, Some(values), None),
                    Status::Indeterminate(why) => (Outcome::NotDetermined, None, Some(reason(why, control.kind))),
                };
                controls.push(ControlStatus {
                    item,
                    what: label,
                    member,
                    outcome,
                    measured_mm: values.map(|v| v.measured_mm),
                    lower_mm: values.map(|v| v.lower_mm),
                    upper_mm: values.map(|v| v.upper_mm),
                    reason: why,
                });
            }
        }
        // A pattern's member number means nothing on an item with one feature.
        for control in &mut controls {
            let several = self.pmi().item(&control.item).is_some_and(|item| item.features().len() > 1);
            if !several {
                control.member = None;
            }
        }
        let outcome = worst.map(|verdict| match verdict {
            Verdict::InTolerance => Outcome::InTolerance,
            Verdict::OutOfTolerance => Outcome::OutOfTolerance,
            Verdict::Indeterminate => Outcome::NotDetermined,
        });
        FaceTolerance { outcome, controls }
    }
}
