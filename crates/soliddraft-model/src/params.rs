//! The numbers typed into features, listed so the values table can show and drive them.
//!
//! Every parameter has a stable identity, an [`Input`], and a short label such as
//! `Depth` or `D2`. The table names it after its feature, as in `BossExtrude1.Depth`.

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::{Grade, HoleDepth, HoleHead, PointGrade, RadialGrade, as_meant};
use soliddraft_sketch::ConstraintKind;

use crate::plastic::RibThickness;
use crate::values::Input;
use crate::{BuiltinShape, EndCondition, Feature, FeatureKind, PatternSpec, ProfileSource, SketchPlane};

/// A numeric field of a feature other than a sketch dimension or an extrusion's depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Parameter {
    /// A built-in rectangle's width.
    Width,
    /// A built-in rectangle's height, or how far a wrap rises or sinks.
    Height,
    /// A built-in circle's or a hole's diameter.
    Diameter,
    /// A counterbore's or countersink's diameter at the entry.
    HeadDiameter,
    /// A counterbore's depth.
    HeadDepth,
    /// A countersink's full angle.
    HeadAngle,
    /// A revolve's sweep, a draft's tilt, or the angle between circular pattern copies.
    Angle,
    /// A fillet's radius, or a lattice's constant beam radius.
    Radius,
    /// A graded lattice's beam radius where the grade starts.
    RadiusStart,
    /// A graded lattice's beam radius where the grade ends.
    RadiusEnd,
    /// Where a graded lattice's radius starts, along its axis.
    RadiusStartAt,
    /// Where a graded lattice's radius ends, along its axis.
    RadiusEndAt,
    /// A gyroid's constant level.
    Level,
    /// A graded gyroid's level where the grade starts.
    LevelStart,
    /// A graded gyroid's level where the grade ends.
    LevelEnd,
    /// Where a graded gyroid's level starts, along its axis.
    LevelStartAt,
    /// Where a graded gyroid's level ends, along its axis.
    LevelEndAt,
    /// The accuracy a lattice or gyroid is proven to.
    Accuracy,
    /// The smallest detail a lattice or gyroid keeps.
    MinDetail,
    /// A chamfer's distance.
    Distance,
    /// A chamfer's second setback.
    OtherDistance,
    /// A blind hole's depth.
    Depth,
    /// The distance between linear pattern copies.
    Spacing,
    /// How many copies a pattern makes, the original included.
    Count,
    /// A shell or thicken feature's constant wall thickness.
    Thickness,
    /// Wall thickness at the first grade anchor.
    ThicknessStart,
    /// Wall thickness at the second grade anchor.
    ThicknessEnd,
    /// Part coordinate of the first thickness anchor.
    ThicknessStartAt,
    /// Part coordinate of the second thickness anchor.
    ThicknessEndAt,
    /// A plane's distance from what it is offset from, or how far a sweep's, a split's or
    /// an imprint's path is offset.
    Offset,
    /// A lattice's cell edge.
    CellSize,
    /// A gyroid's period.
    Period,
    /// A sheet's K factor.
    KFactor,
    /// An edge flange's length, or a snap hook's to its catch.
    Length,
    /// An extrusion's taper.
    Taper,
    /// The draft of a parting plane, or a plastic feature's own.
    Draft,
    /// A moulded part's wall.
    Wall,
    /// A parting plane's turn about its horizontal axis.
    TiltX,
    /// A parting plane's turn about its vertical axis.
    TiltY,
    /// A rib's thickness as a percentage of the wall.
    WallShare,
    /// The diameter of a boss's hole.
    HoleDiameter,
    /// The depth of a boss's hole.
    HoleDepth,
    /// A lip's distance from the outline.
    Inset,
    /// The gap a lip, groove or window leaves.
    Clearance,
    /// How far a snap hook's catch stands out.
    Catch,
    /// The slope of a snap hook's lead-in.
    LeadIn,
}

/// The parameters that came with the plastic part tools.
pub(crate) const WITH_PLASTIC: [Parameter; 12] = [
    Parameter::Taper,
    Parameter::Draft,
    Parameter::Wall,
    Parameter::TiltX,
    Parameter::TiltY,
    Parameter::WallShare,
    Parameter::HoleDiameter,
    Parameter::HoleDepth,
    Parameter::Inset,
    Parameter::Clearance,
    Parameter::Catch,
    Parameter::LeadIn,
];

impl Parameter {
    /// What the user reads, the words the feature's own panel uses.
    pub fn words(self) -> String {
        match self {
            Parameter::OtherDistance => "Distance 2".into(),
            Parameter::MinDetail => "Minimum detail".into(),
            Parameter::TiltX => "Tilt about X".into(),
            Parameter::TiltY => "Tilt about Y".into(),
            Parameter::WallShare => "Share of the wall".into(),
            Parameter::LeadIn => "Lead-in".into(),
            // "HeadDiameter" is "Head diameter".
            _ => {
                let mut words = self.key().replace('_', " ");
                words[..1].make_ascii_uppercase();
                // Where a gradient starts and ends, as its panel says it.
                for (at, said) in [(" start at", " from"), (" end at", " to")] {
                    words = words.replace(at, said);
                }
                words
            }
        }
    }

    /// The last part of the parameter's default name in formulas, such as `HeadDiameter`. The
    /// user reads [`Self::words`].
    pub fn label(self) -> &'static str {
        match self {
            Parameter::Width => "Width",
            Parameter::Height => "Height",
            Parameter::Diameter => "Diameter",
            Parameter::HeadDiameter => "HeadDiameter",
            Parameter::HeadDepth => "HeadDepth",
            Parameter::HeadAngle => "HeadAngle",
            Parameter::Angle => "Angle",
            Parameter::Radius => "Radius",
            Parameter::RadiusStart => "RadiusStart",
            Parameter::RadiusEnd => "RadiusEnd",
            Parameter::RadiusStartAt => "RadiusStartAt",
            Parameter::RadiusEndAt => "RadiusEndAt",
            Parameter::Level => "Level",
            Parameter::LevelStart => "LevelStart",
            Parameter::LevelEnd => "LevelEnd",
            Parameter::LevelStartAt => "LevelStartAt",
            Parameter::LevelEndAt => "LevelEndAt",
            Parameter::Accuracy => "Accuracy",
            Parameter::MinDetail => "MinDetail",
            Parameter::Distance => "Distance",
            Parameter::OtherDistance => "OtherDistance",
            Parameter::Depth => "Depth",
            Parameter::Spacing => "Spacing",
            Parameter::Count => "Count",
            Parameter::Thickness => "Thickness",
            Parameter::ThicknessStart => "ThicknessStart",
            Parameter::ThicknessEnd => "ThicknessEnd",
            Parameter::ThicknessStartAt => "ThicknessStartAt",
            Parameter::ThicknessEndAt => "ThicknessEndAt",
            Parameter::Offset => "Offset",
            Parameter::CellSize => "CellSize",
            Parameter::Period => "Period",
            Parameter::KFactor => "KFactor",
            Parameter::Length => "Length",
            Parameter::Taper => "Taper",
            Parameter::Draft => "Draft",
            Parameter::Wall => "Wall",
            Parameter::TiltX => "TiltX",
            Parameter::TiltY => "TiltY",
            Parameter::WallShare => "WallShare",
            Parameter::HoleDiameter => "HoleDiameter",
            Parameter::HoleDepth => "HoleDepth",
            Parameter::Inset => "Inset",
            Parameter::Clearance => "Clearance",
            Parameter::Catch => "Catch",
            Parameter::LeadIn => "LeadIn",
        }
    }

    /// The key a feature summary lists its expression under: the label in snake case.
    pub fn key(self) -> String {
        let mut out = String::new();
        for (i, c) in self.label().chars().enumerate() {
            if c.is_ascii_uppercase() && i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        }
        out
    }
}

/// What a parameter measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    /// Millimetres.
    Length,
    /// Degrees.
    Angle,
    /// A whole number.
    Count,
    /// A plain number, such as a gyroid's level.
    Number,
}

impl Unit {
    /// The unit's symbol, empty for a count.
    pub fn symbol(self) -> &'static str {
        match self {
            Unit::Length => "mm",
            Unit::Angle => "deg",
            Unit::Count | Unit::Number => "",
        }
    }

    pub(crate) fn dimensions(self) -> (i32, i32) {
        match self {
            Unit::Length => (1, 0),
            Unit::Angle => (0, 1),
            Unit::Count | Unit::Number => (0, 0),
        }
    }
}

/// One number a feature stores.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    /// Stable identity.
    pub input: Input,
    /// The last part of its default name in formulas, such as `Depth` or `D2`.
    pub label: String,
    /// What the user reads, such as `Head diameter` or `Distance`.
    pub words: String,
    /// What it measures.
    pub unit: Unit,
    /// The stored number.
    pub value: f64,
}

/// The numbers `feature` stores, in the order its property panel shows them.
pub fn parameters(feature: &Feature) -> Vec<Param> {
    let id = feature.id;
    let param = |parameter: Parameter, unit: Unit, value: f64| Param {
        input: Input::Parameter { feature: id, parameter },
        label: parameter.label().to_owned(),
        words: parameter.words(),
        unit,
        value,
    };
    let mut out = Vec::new();
    match &feature.kind {
        FeatureKind::ReferencePlane(plane) if !matches!(plane, SketchPlane::Face { .. }) => {
            out.push(param(Parameter::Offset, Unit::Length, plane.offset()))
        }
        FeatureKind::ReferencePlane(_) => {}
        FeatureKind::Sketch(sketch) => {
            if !matches!(sketch.plane, SketchPlane::Face { .. }) {
                out.push(param(Parameter::Offset, Unit::Length, sketch.plane.offset()));
            }
            let dimensions = sketch.sketch.constraints.iter().filter(|c| c.is_dimension()).enumerate();
            for (n, c) in dimensions {
                let Some(value) = c.value() else { continue };
                let unit = if matches!(c.kind, ConstraintKind::Angle { .. }) { Unit::Angle } else { Unit::Length };
                let input = Input::Dimension { feature: id, constraint: c.id };
                out.push(Param { input, label: format!("D{}", n + 1), words: c.name().to_owned(), unit, value });
            }
        }
        FeatureKind::Extrude(e) => {
            match e.profile {
                ProfileSource::Shape { shape: BuiltinShape::Rectangle { width, height }, .. } => {
                    out.push(param(Parameter::Width, Unit::Length, width));
                    out.push(param(Parameter::Height, Unit::Length, height));
                }
                ProfileSource::Shape { shape: BuiltinShape::Circle { diameter }, .. } => {
                    out.push(param(Parameter::Diameter, Unit::Length, diameter));
                }
                ProfileSource::Sketch { .. } => {}
            }
            if let EndCondition::Blind { depth } = e.end {
                out.push(Param {
                    input: Input::Depth { feature: id },
                    label: "Depth".into(),
                    words: "Depth".into(),
                    unit: Unit::Length,
                    value: depth,
                });
            }
            if let Some(taper) = e.options.taper {
                out.push(param(Parameter::Taper, Unit::Angle, taper));
            }
        }
        FeatureKind::Parting(p) => {
            if !matches!(p.plane, SketchPlane::Face { .. }) {
                out.push(param(Parameter::Offset, Unit::Length, p.plane.offset()));
            }
            out.push(param(Parameter::TiltX, Unit::Angle, p.tilt_x_deg));
            out.push(param(Parameter::TiltY, Unit::Angle, p.tilt_y_deg));
            out.push(param(Parameter::Draft, Unit::Angle, p.draft_deg));
            out.push(param(Parameter::Wall, Unit::Length, p.wall));
        }
        FeatureKind::Rib(r) => {
            out.push(param(Parameter::Height, Unit::Length, r.height));
            match r.thickness {
                RibThickness::Wall { percent } => out.push(param(Parameter::WallShare, Unit::Number, percent)),
                RibThickness::Length { thickness } => {
                    out.push(param(Parameter::Thickness, Unit::Length, thickness));
                }
            }
            out.extend(r.draft_deg.map(|draft| param(Parameter::Draft, Unit::Angle, draft)));
        }
        FeatureKind::Boss(b) => {
            out.push(param(Parameter::Diameter, Unit::Length, b.diameter));
            out.push(param(Parameter::Height, Unit::Length, b.height));
            if let Some(hole) = b.hole {
                out.push(param(Parameter::HoleDiameter, Unit::Length, hole.diameter));
                out.push(param(Parameter::HoleDepth, Unit::Length, hole.depth));
            }
            out.extend(b.draft_deg.map(|draft| param(Parameter::Draft, Unit::Angle, draft)));
        }
        FeatureKind::Lip(l) => {
            out.push(param(Parameter::Width, Unit::Length, l.width));
            out.push(param(Parameter::Height, Unit::Length, l.height));
            out.extend(l.inset.map(|inset| param(Parameter::Inset, Unit::Length, inset)));
            out.push(param(Parameter::Clearance, Unit::Length, l.clearance));
            out.extend(l.draft_deg.map(|draft| param(Parameter::Draft, Unit::Angle, draft)));
        }
        FeatureKind::Snap(s) => {
            out.push(param(Parameter::Width, Unit::Length, s.width));
            out.push(param(Parameter::Thickness, Unit::Length, s.thickness));
            out.push(param(Parameter::Length, Unit::Length, s.length));
            out.push(param(Parameter::Catch, Unit::Length, s.catch));
            out.push(param(Parameter::LeadIn, Unit::Angle, s.lead_deg));
            out.push(param(Parameter::Clearance, Unit::Length, s.clearance));
            out.extend(s.draft_deg.map(|draft| param(Parameter::Draft, Unit::Angle, draft)));
        }
        FeatureKind::Revolve(r) => out.push(param(Parameter::Angle, Unit::Angle, r.angle_deg)),
        FeatureKind::Fillet(b) => out.push(param(Parameter::Radius, Unit::Length, b.size)),
        FeatureKind::Chamfer(b) => {
            out.push(param(Parameter::Distance, Unit::Length, b.size));
            if let Some(other) = b.other_distance {
                out.push(param(Parameter::OtherDistance, Unit::Length, other));
            }
        }
        FeatureKind::Hole(h) => {
            out.push(param(Parameter::Diameter, Unit::Length, h.diameter));
            if let Some(HoleDepth::Blind { depth }) = h.specified_depth() {
                out.push(param(Parameter::Depth, Unit::Length, depth));
            }
            match h.head {
                Some(HoleHead::Counterbore { diameter, depth }) => {
                    out.push(param(Parameter::HeadDiameter, Unit::Length, diameter));
                    out.push(param(Parameter::HeadDepth, Unit::Length, depth));
                }
                Some(HoleHead::Countersink { diameter, angle_deg }) => {
                    out.push(param(Parameter::HeadDiameter, Unit::Length, diameter));
                    out.push(param(Parameter::HeadAngle, Unit::Angle, angle_deg));
                }
                None => {}
            }
        }
        FeatureKind::Thread(t) => {
            if let Some(length) = t.thread.length {
                out.push(param(Parameter::Length, Unit::Length, length));
            }
        }
        FeatureKind::Pattern(p) => match p.layout {
            PatternSpec::Linear { spacing, count, .. } => {
                out.push(param(Parameter::Spacing, Unit::Length, spacing));
                out.push(param(Parameter::Count, Unit::Count, f64::from(count)));
            }
            PatternSpec::Circular { count, angle, .. } => {
                out.push(param(Parameter::Count, Unit::Count, f64::from(count)));
                out.push(param(Parameter::Angle, Unit::Angle, angle));
            }
        },
        FeatureKind::Draft(d) => out.push(param(Parameter::Angle, Unit::Angle, d.angle)),
        FeatureKind::Offset(o) => out.push(param(Parameter::Distance, Unit::Length, o.distance)),
        FeatureKind::Wrap(w) if w.mode != soliddraft_kernel_api::WrapMode::Scribe => {
            out.push(param(Parameter::Height, Unit::Length, w.height))
        }
        FeatureKind::Wrap(_) => {}
        FeatureKind::Thicken(crate::ThickenFeature { thickness, .. })
        | FeatureKind::Shell(crate::ShellFeature { thickness, .. }) => {
            for (parameter, value) in grade_values(thickness, THICKNESS) {
                out.push(param(parameter, Unit::Length, value));
            }
        }
        FeatureKind::Lattice(l) => {
            if let Some(size) = l.cell_size_mm {
                out.push(param(Parameter::CellSize, Unit::Length, size));
            }
            if let Some(grade) = &l.radius_mm {
                for (parameter, value) in grade_values(grade, RADIUS) {
                    let unit = Unit::Length;
                    out.push(param(parameter, unit, value));
                }
            }
            out.push(param(Parameter::Accuracy, Unit::Length, l.accuracy_mm));
            out.push(param(Parameter::MinDetail, Unit::Length, l.min_detail_mm));
        }
        FeatureKind::Gyroid(g) => {
            out.push(param(Parameter::Period, Unit::Length, g.period_mm));
            for (parameter, value) in grade_values(&g.level, LEVEL) {
                let at = matches!(parameter, Parameter::LevelStartAt | Parameter::LevelEndAt);
                out.push(param(parameter, if at { Unit::Length } else { Unit::Number }, value));
            }
            out.push(param(Parameter::Accuracy, Unit::Length, g.accuracy_mm));
            out.push(param(Parameter::MinDetail, Unit::Length, g.min_detail_mm));
        }
        FeatureKind::Slot(s) => {
            out.push(param(Parameter::Width, Unit::Length, s.width));
            if let HoleDepth::Blind { depth } = s.depth {
                out.push(param(Parameter::Depth, Unit::Length, depth));
            }
            if let crate::slot::SlotSection::RoundedU { radius } = s.section {
                out.push(param(Parameter::Radius, Unit::Length, radius));
            }
        }
        FeatureKind::BaseFlange(b) => {
            out.push(param(Parameter::Thickness, Unit::Length, b.sheet.thickness));
            out.push(param(Parameter::Radius, Unit::Length, b.sheet.radius));
            // A bend table replaces the K factor.
            if b.sheet.table.is_none() {
                out.push(param(Parameter::KFactor, Unit::Number, b.sheet.k_factor));
            }
            if let Some(width) = b.width {
                out.push(param(Parameter::Width, Unit::Length, width));
            }
        }
        FeatureKind::EdgeFlange(e) => {
            out.push(param(Parameter::Length, Unit::Length, e.length));
            out.push(param(Parameter::Angle, Unit::Angle, e.angle_deg));
            if let Some(radius) = e.radius {
                out.push(param(Parameter::Radius, Unit::Length, radius));
            }
            out.push(param(Parameter::Offset, Unit::Length, e.offset));
            if let Some(width) = e.width {
                out.push(param(Parameter::Width, Unit::Length, width));
            }
        }
        FeatureKind::Shape(edit) => {
            if let Some(offset) = path_offset(edit) {
                out.push(param(Parameter::Offset, Unit::Length, offset.distance));
            }
        }
        FeatureKind::Sweep(s) => {
            if let Some(offset) = &s.path.offset {
                out.push(param(Parameter::Offset, Unit::Length, offset.distance));
            }
        }
        FeatureKind::Combine { .. }
        | FeatureKind::Scan(_)
        | FeatureKind::Loft(_)
        | FeatureKind::Mirror(_)
        | FeatureKind::DirectFace(_)
        | FeatureKind::ImportStep(_)
        | FeatureKind::Form(_) => {}
    }
    out
}

/// The stored number behind `input`, and its unit, if `features` still has it.
pub(crate) fn read(features: &[Feature], input: &Input) -> Option<(f64, Unit)> {
    let feature = features.iter().find(|f| f.id == input.feature())?;
    parameters(feature).into_iter().find(|p| p.input == *input).map(|p| (p.value, p.unit))
}

/// Stores `value` in `feature` as the number behind `input`. A sketch is solved again.
pub(crate) fn write(feature: &mut Feature, input: &Input, value: f64) -> Result<(), String> {
    let name = feature.name.clone();
    let positive = |what: &str| {
        if value > 0.0 { Ok(value) } else { Err(format!("{name}: the {what} must be greater than 0")) }
    };
    match (input, &mut feature.kind) {
        (Input::Depth { .. }, FeatureKind::Extrude(e)) => {
            if value <= 0.0 {
                return Err("depth must be positive".into());
            }
            e.end = EndCondition::Blind { depth: value };
        }
        (Input::Dimension { constraint, .. }, FeatureKind::Sketch(sketch)) => {
            let c =
                sketch.sketch.constraint_mut(*constraint).filter(|c| c.value().is_some()).ok_or("no such dimension")?;
            if !value.is_finite() {
                return Err(format!("{name}: the dimension must be a finite number"));
            }
            if !matches!(c.kind, soliddraft_sketch::ConstraintKind::Angle { .. }) {
                positive("dimension length")?;
            }
            if c.value() != Some(value) {
                c.set_value(value);
                soliddraft_sketch::solve::solve(&mut sketch.sketch, None, true);
                if let soliddraft_sketch::SolveStatus::Failed(e) = &sketch.sketch.status {
                    return Err(e.clone());
                }
            }
        }
        (Input::Parameter { parameter, .. }, kind) => write_parameter(kind, *parameter, value, &positive)?,
        _ => return Err(format!("{name} has no such value")),
    }
    Ok(())
}

fn write_parameter(
    kind: &mut FeatureKind,
    parameter: Parameter,
    value: f64,
    positive: &dyn Fn(&str) -> Result<f64, String>,
) -> Result<(), String> {
    let missing = || Err::<(), String>(format!("this feature has no {}", parameter.words().to_lowercase()));
    match (kind, parameter) {
        (FeatureKind::ReferencePlane(plane), Parameter::Offset) => match plane {
            SketchPlane::Feature { offset, .. }
            | SketchPlane::Datum { offset, .. }
            | SketchPlane::FaceOffset { offset, .. } => *offset = value,
            SketchPlane::Face { .. } | SketchPlane::Context { .. } => return missing(),
        },
        (FeatureKind::Sketch(s), Parameter::Offset) => match &mut s.plane {
            SketchPlane::Feature { offset, .. }
            | SketchPlane::Datum { offset, .. }
            | SketchPlane::FaceOffset { offset, .. }
            | SketchPlane::Context { offset, .. } => *offset = value,
            SketchPlane::Face { .. } => return missing(),
        },
        (FeatureKind::Extrude(e), Parameter::Width | Parameter::Height | Parameter::Diameter) => {
            let ProfileSource::Shape { shape, .. } = &mut e.profile else { return missing() };
            match (shape, parameter) {
                (BuiltinShape::Rectangle { width, .. }, Parameter::Width) => *width = positive("width")?,
                (BuiltinShape::Rectangle { height, .. }, Parameter::Height) => *height = positive("height")?,
                (BuiltinShape::Circle { diameter }, Parameter::Diameter) => *diameter = positive("diameter")?,
                _ => return missing(),
            }
        }
        (FeatureKind::Extrude(e), Parameter::Taper) if e.options.taper.is_some() => {
            if !(value.is_finite() && value.abs() < 90.0) {
                return Err("a taper must be between -90 and 90 degrees".into());
            }
            e.options.taper = Some(value);
        }
        (FeatureKind::Parting(p), Parameter::Offset) => match &mut p.plane {
            SketchPlane::Feature { offset, .. }
            | SketchPlane::Datum { offset, .. }
            | SketchPlane::FaceOffset { offset, .. } => *offset = value,
            SketchPlane::Face { .. } | SketchPlane::Context { .. } => return missing(),
        },
        (FeatureKind::Parting(p), Parameter::TiltX) => p.tilt_x_deg = value,
        (FeatureKind::Parting(p), Parameter::TiltY) => p.tilt_y_deg = value,
        (FeatureKind::Parting(p), Parameter::Draft) => p.draft_deg = value,
        (FeatureKind::Parting(p), Parameter::Wall) => p.wall = positive("wall")?,
        (FeatureKind::Rib(r), Parameter::Height) => r.height = positive("height")?,
        (FeatureKind::Rib(r), Parameter::WallShare) => match &mut r.thickness {
            RibThickness::Wall { percent } => *percent = positive("share of the wall")?,
            RibThickness::Length { .. } => return missing(),
        },
        (FeatureKind::Rib(r), Parameter::Thickness) => match &mut r.thickness {
            RibThickness::Length { thickness } => *thickness = positive("thickness")?,
            RibThickness::Wall { .. } => return missing(),
        },
        (FeatureKind::Rib(r), Parameter::Draft) if r.draft_deg.is_some() => r.draft_deg = Some(value),
        (FeatureKind::Boss(b), Parameter::Diameter) => b.diameter = positive("diameter")?,
        (FeatureKind::Boss(b), Parameter::Height) => b.height = positive("height")?,
        (FeatureKind::Boss(b), Parameter::HoleDiameter | Parameter::HoleDepth) => {
            let Some(hole) = &mut b.hole else { return missing() };
            if parameter == Parameter::HoleDiameter {
                hole.diameter = positive("hole's diameter")?;
            } else {
                hole.depth = positive("hole's depth")?;
            }
        }
        (FeatureKind::Boss(b), Parameter::Draft) if b.draft_deg.is_some() => b.draft_deg = Some(value),
        (FeatureKind::Lip(l), Parameter::Width) => l.width = positive("width")?,
        (FeatureKind::Lip(l), Parameter::Height) => l.height = positive("height")?,
        (FeatureKind::Lip(l), Parameter::Inset) if l.inset.is_some() => l.inset = Some(value),
        (FeatureKind::Lip(l), Parameter::Clearance) => l.clearance = value,
        (FeatureKind::Lip(l), Parameter::Draft) if l.draft_deg.is_some() => l.draft_deg = Some(value),
        (FeatureKind::Snap(s), Parameter::Width) => s.width = positive("width")?,
        (FeatureKind::Snap(s), Parameter::Thickness) => s.thickness = positive("thickness")?,
        (FeatureKind::Snap(s), Parameter::Length) => s.length = positive("length")?,
        (FeatureKind::Snap(s), Parameter::Catch) => s.catch = positive("catch")?,
        (FeatureKind::Snap(s), Parameter::LeadIn) => s.lead_deg = value,
        (FeatureKind::Snap(s), Parameter::Clearance) => s.clearance = value,
        (FeatureKind::Snap(s), Parameter::Draft) if s.draft_deg.is_some() => s.draft_deg = Some(value),
        (FeatureKind::Revolve(r), Parameter::Angle) => {
            let turn = as_meant(value);
            if !(turn > 0.0 && turn <= 360.0) {
                return Err("a revolve's angle must be more than 0 and at most 360 degrees".into());
            }
            r.angle_deg = turn;
        }
        (FeatureKind::Fillet(b), Parameter::Radius) => b.size = positive("radius")?,
        (FeatureKind::Chamfer(b), Parameter::Distance) => b.size = positive("distance")?,
        (FeatureKind::Chamfer(b), Parameter::OtherDistance) if b.other_distance.is_some() => {
            b.other_distance = Some(positive("second distance")?);
        }
        (FeatureKind::Slot(s), Parameter::Width) => s.width = positive("width")?,
        (FeatureKind::Slot(s), Parameter::Depth) if matches!(s.depth, HoleDepth::Blind { .. }) => {
            s.depth = HoleDepth::Blind { depth: positive("depth")? };
        }
        (FeatureKind::Slot(s), Parameter::Radius) => match &mut s.section {
            crate::slot::SlotSection::RoundedU { radius } => *radius = positive("radius")?,
            _ => return missing(),
        },
        (FeatureKind::BaseFlange(b), Parameter::Thickness) => b.sheet.thickness = positive("sheet thickness")?,
        (FeatureKind::BaseFlange(b), Parameter::Radius) => b.sheet.radius = positive("inside radius")?,
        (FeatureKind::BaseFlange(b), Parameter::KFactor) if b.sheet.table.is_none() => {
            if !(0.0..=1.0).contains(&value) {
                return Err("the K factor must be between 0 and 1".into());
            }
            b.sheet.k_factor = value;
        }
        (FeatureKind::BaseFlange(b), Parameter::Width) if b.width.is_some() => b.width = Some(positive("width")?),
        (FeatureKind::EdgeFlange(e), Parameter::Length) => e.length = positive("length")?,
        (FeatureKind::EdgeFlange(e), Parameter::Angle) => e.angle_deg = positive("bend angle")?,
        (FeatureKind::EdgeFlange(e), Parameter::Radius) if e.radius.is_some() => {
            e.radius = Some(positive("inside radius")?);
        }
        (FeatureKind::EdgeFlange(e), Parameter::Offset) if value >= 0.0 => e.offset = value,
        (FeatureKind::EdgeFlange(_), Parameter::Offset) => return Err("the flange's offset cannot be negative".into()),
        (FeatureKind::EdgeFlange(e), Parameter::Width) if e.width.is_some() => e.width = Some(positive("width")?),
        (FeatureKind::Thread(t), Parameter::Length) if t.thread.length.is_some() => {
            t.thread.length = Some(positive("thread length")?);
        }
        (FeatureKind::Hole(h), Parameter::Diameter) => h.diameter = positive("diameter")?,
        (FeatureKind::Hole(h), Parameter::Depth) if matches!(h.specified_depth(), Some(HoleDepth::Blind { .. })) => {
            h.set_depth(HoleDepth::Blind { depth: positive("depth")? });
        }
        (FeatureKind::Hole(h), Parameter::HeadDiameter) => match &mut h.head {
            Some(HoleHead::Counterbore { diameter, .. } | HoleHead::Countersink { diameter, .. }) => {
                *diameter = positive("head diameter")?
            }
            None => return missing(),
        },
        (FeatureKind::Hole(h), Parameter::HeadDepth) => match &mut h.head {
            Some(HoleHead::Counterbore { depth, .. }) => *depth = positive("head depth")?,
            _ => return missing(),
        },
        (FeatureKind::Hole(h), Parameter::HeadAngle) => match &mut h.head {
            Some(HoleHead::Countersink { angle_deg, .. }) => {
                if !(value > 0.0 && value < 180.0) {
                    return Err("a countersink's angle must be more than 0 and less than 180 degrees".into());
                }
                *angle_deg = value
            }
            _ => return missing(),
        },
        (
            FeatureKind::Lattice(l),
            p @ (Parameter::Radius
            | Parameter::RadiusStart
            | Parameter::RadiusEnd
            | Parameter::RadiusStartAt
            | Parameter::RadiusEndAt),
        ) => {
            let Some(grade) = &mut l.radius_mm else { return missing() };
            let at = matches!(p, Parameter::RadiusStartAt | Parameter::RadiusEndAt);
            let value = if at { value } else { positive("beam radius")? };
            if !write_grade(grade, RADIUS, p, value) {
                return missing();
            }
        }
        (
            FeatureKind::Gyroid(g),
            p @ (Parameter::Level
            | Parameter::LevelStart
            | Parameter::LevelEnd
            | Parameter::LevelStartAt
            | Parameter::LevelEndAt),
        ) => {
            if !write_grade(&mut g.level, LEVEL, p, value) {
                return missing();
            }
        }
        (FeatureKind::Lattice(l), Parameter::Accuracy) => l.accuracy_mm = positive("accuracy")?,
        (FeatureKind::Lattice(l), Parameter::MinDetail) => l.min_detail_mm = positive("smallest detail")?,
        (FeatureKind::Gyroid(g), Parameter::Accuracy) => g.accuracy_mm = positive("accuracy")?,
        (FeatureKind::Gyroid(g), Parameter::MinDetail) => g.min_detail_mm = positive("smallest detail")?,
        (FeatureKind::Pattern(p), Parameter::Count) => {
            if value.fract() != 0.0 || !(2.0..=10_000.0).contains(&value) {
                return Err("a pattern's count must be a whole number of at least 2".into());
            }
            match &mut p.layout {
                PatternSpec::Linear { count, .. } | PatternSpec::Circular { count, .. } => *count = value as u32,
            }
        }
        (FeatureKind::Pattern(p), Parameter::Spacing) => match &mut p.layout {
            PatternSpec::Linear { spacing, .. } => *spacing = positive("spacing")?,
            PatternSpec::Circular { .. } => return missing(),
        },
        (FeatureKind::Pattern(p), Parameter::Angle) => match &mut p.layout {
            PatternSpec::Circular { angle, .. } => *angle = value,
            PatternSpec::Linear { .. } => return missing(),
        },
        (FeatureKind::Draft(d), Parameter::Angle) => d.angle = value,
        (FeatureKind::Wrap(w), Parameter::Height) if w.mode != soliddraft_kernel_api::WrapMode::Scribe => {
            w.height = positive("height")?
        }
        (FeatureKind::Offset(o), Parameter::Distance) => {
            if value == 0.0 {
                return Err("offset distance must not be zero".into());
            }
            o.distance = value;
        }
        (
            FeatureKind::Thicken(crate::ThickenFeature { thickness, .. })
            | FeatureKind::Shell(crate::ShellFeature { thickness, .. }),
            p,
        ) if THICKNESS.contains(&p) => {
            let at = matches!(p, Parameter::ThicknessStartAt | Parameter::ThicknessEndAt);
            let value = if at { value } else { positive("thickness")? };
            if !write_grade(thickness, THICKNESS, p, value) {
                return missing();
            }
        }
        (FeatureKind::Lattice(l), Parameter::CellSize) if l.cell_size_mm.is_some() => {
            l.cell_size_mm = Some(positive("cell size")?)
        }
        (FeatureKind::Gyroid(g), Parameter::Period) => g.period_mm = positive("period")?,
        (
            FeatureKind::Shape(
                soliddraft_kernel_api::ShapeEdit::SplitBySheet { path, .. }
                | soliddraft_kernel_api::ShapeEdit::ImprintPath { path, .. },
            )
            | FeatureKind::Sweep(crate::SweepFeature { path, .. }),
            Parameter::Offset,
        ) => match &mut path.offset {
            // Catallax fits the offset within a thousandth of a millimetre.
            Some(_) if !value.is_finite() || value.abs() <= 0.001 => {
                return Err("an offset path's distance must be more than 0.001 mm either way".into());
            }
            Some(offset) => offset.distance = value,
            None => return missing(),
        },
        _ => return missing(),
    }
    Ok(())
}

/// The offset of a split's or an imprint's path, when it has one.
fn path_offset(edit: &crate::ShapeEdit) -> Option<&soliddraft_kernel_api::PathOffset> {
    match edit {
        soliddraft_kernel_api::ShapeEdit::SplitBySheet { path, .. }
        | soliddraft_kernel_api::ShapeEdit::ImprintPath { path, .. } => path.offset.as_ref(),
        _ => None,
    }
}

/// A feature name as the first part of a parameter name: letters, digits and underscores.
pub(crate) fn name_part(feature: &Feature) -> String {
    let mut out: String = feature.name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    if crate::value_expr::check_name(&out).is_err() {
        out.insert(0, 'F');
    }
    if out.len() > 100 {
        out.truncate(100);
    }
    out
}

/// A grade's parameters: the constant, or the start and end values and where they apply.
/// A distance grade's near and far values are its start and end, and its span is where
/// the end applies; a radial or point grade's distances are where its values apply.
type GradeNames = [Parameter; 5];
const RADIUS: GradeNames =
    [Parameter::Radius, Parameter::RadiusStart, Parameter::RadiusEnd, Parameter::RadiusStartAt, Parameter::RadiusEndAt];
const THICKNESS: GradeNames = [
    Parameter::Thickness,
    Parameter::ThicknessStart,
    Parameter::ThicknessEnd,
    Parameter::ThicknessStartAt,
    Parameter::ThicknessEndAt,
];
const LEVEL: GradeNames =
    [Parameter::Level, Parameter::LevelStart, Parameter::LevelEnd, Parameter::LevelStartAt, Parameter::LevelEndAt];

fn grade_values<F>(grade: &Grade<F>, names: GradeNames) -> Vec<(Parameter, f64)> {
    match grade {
        Grade::Constant(v) => vec![(names[0], *v)],
        Grade::Linear(l) => vec![(names[1], l.start), (names[2], l.end), (names[3], l.from), (names[4], l.to)],
        Grade::Distance(d) => vec![(names[1], d.near), (names[2], d.far), (names[4], d.span)],
        Grade::Radial(RadialGrade { from, to, start, end, .. })
        | Grade::Point(PointGrade { from, to, start, end, .. }) => {
            vec![(names[1], *start), (names[2], *end), (names[3], *from), (names[4], *to)]
        }
    }
}

/// Sets one of a grade's numbers; false when the grade has no such number.
fn write_grade<F>(grade: &mut Grade<F>, names: GradeNames, parameter: Parameter, value: f64) -> bool {
    let slot = match grade {
        Grade::Constant(v) if parameter == names[0] => v,
        Grade::Linear(l) if parameter == names[1] => &mut l.start,
        Grade::Linear(l) if parameter == names[2] => &mut l.end,
        Grade::Linear(l) if parameter == names[3] => &mut l.from,
        Grade::Linear(l) if parameter == names[4] => &mut l.to,
        Grade::Distance(d) if parameter == names[1] => &mut d.near,
        Grade::Distance(d) if parameter == names[2] => &mut d.far,
        Grade::Distance(d) if parameter == names[4] => &mut d.span,
        Grade::Radial(RadialGrade { start, .. }) | Grade::Point(PointGrade { start, .. }) if parameter == names[1] => {
            start
        }
        Grade::Radial(RadialGrade { end, .. }) | Grade::Point(PointGrade { end, .. }) if parameter == names[2] => end,
        Grade::Radial(RadialGrade { from, .. }) | Grade::Point(PointGrade { from, .. }) if parameter == names[3] => {
            from
        }
        Grade::Radial(RadialGrade { to, .. }) | Grade::Point(PointGrade { to, .. }) if parameter == names[4] => to,
        _ => return false,
    };
    *slot = value;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use soliddraft_kernel_api::{PathOffset, ShapeEdit, Sweep};

    #[test]
    fn an_offset_path_offers_its_distance_as_the_offset_value() {
        let split = |path: Sweep| Feature {
            body: 0,
            id: crate::FeatureId(3),
            name: "Split1".into(),
            kind: FeatureKind::Shape(ShapeEdit::SplitBySheet { path, direction: [0.0, 0.0, 1.0], keep_above: true }),
            suppressed: false,
            via_assistant: false,
        };
        let mut path = Sweep::line([0.0; 3], [10.0, 0.0, 0.0], "travel");
        assert!(parameters(&split(path.clone())).is_empty(), "a path used as drawn has no offset to drive");
        path.offset = Some(PathOffset { distance: 3.0, direction: [0.0, 0.0, 1.0] });
        let mut feature = split(path);
        let [offset]: [Param; 1] = parameters(&feature).try_into().unwrap();
        assert_eq!((offset.label.as_str(), offset.unit, offset.value), ("Offset", Unit::Length, 3.0));
        write(&mut feature, &offset.input, -2.5).unwrap();
        assert_eq!(read(std::slice::from_ref(&feature), &offset.input), Some((-2.5, Unit::Length)));
        // Catallax fits the offset within a thousandth of a millimetre.
        assert!(write(&mut feature, &offset.input, 0.0005).is_err());
        assert_eq!(parameters(&feature)[0].value, -2.5);
        // A sweep's path offers its offset the same way.
        let mut path = Sweep::line([0.0; 3], [10.0, 0.0, 0.0], "travel");
        path.offset = Some(PathOffset { distance: 4.0, direction: [0.0, 0.0, 1.0] });
        let mut sweep = Feature {
            kind: FeatureKind::Sweep(crate::SweepFeature::along(crate::FeatureId(1), path)),
            ..feature.clone()
        };
        let [offset]: [Param; 1] = parameters(&sweep).try_into().unwrap();
        assert_eq!((offset.label.as_str(), offset.value), ("Offset", 4.0));
        write(&mut sweep, &offset.input, 6.0).unwrap();
        assert!(matches!(&sweep.kind, FeatureKind::Sweep(s) if s.path.offset.unwrap().distance == 6.0));
    }
}
