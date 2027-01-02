//! Manufacturing information through Catallax's STEP PMI writer and reader.
//!
//! The app states an item as people do; a STEP file holds dimensions, tolerances and
//! textures one by one. This module converts between the two: decimals to exact
//! rationals and back, the app's face ids to the model's, and a slot, which is one item
//! in the app, to the three dimensions a file holds for it.
//!
//! A file states some values the part only measures: a hole's head sizes and its drill
//! depth. Those come from the caller, measured on the body ([`PmiForStep::holes`]). A
//! value read from a file is what the file states, never a measurement of the part.
//!
//! The writer measures every dimension's nominal on the body. Where the part states another one
//! ([`PmiForStep::stated`]), [`state_nominals`] puts it in the written file.

use std::collections::BTreeMap;

use catallax_import::assembly::PartFace;
use catallax_numbers::{Rational, Refusal};
use catallax_step::pmi as cx;
use soliddraft_kernel_api::pmi::{
    Anchor, At, DatumRef, DatumTarget, Decimal, DimensioningStandard, FitClass, GdtCharacteristic, HoleHead,
    HoleHeadKind, HoleHeadNominals, HoleNominals, HoleThread, MaterialCondition, PartNotes, Pmi, PmiForStep, PmiItem,
    PmiKind, PositionControl, PositionFrame, PositionSegment, ProjectedZone, SizeKind, SkippedPmi, StepCamera,
    StepGraphic, StepPmi, StepPmiEdit, StepView, StepViewWritten, SurfaceProcess, TargetArea, TargetKind, Tolerance,
    roughness,
};
use soliddraft_kernel_api::pmi::{KEEP_ON_DRAWING, StepProductNotes};
use soliddraft_kernel_api::{
    ApproximateStep, BodyId, FaceId, KernelError, KernelResult, StepExport, StepOptions, StepReport,
};

use crate::approximate::ModelBody;
use crate::numerical;

/// The names a file gives the three dimensions of a slot, after the slot's own.
const SLOT_LENGTH: &str = "length";
const SLOT_WIDTH: &str = "width";
const SLOT_RADIUS: &str = "end radius";

fn part_name(id: &str, part: &str) -> String {
    format!("{id}/{part}")
}

fn invalid(id: &str, what: &str) -> KernelError {
    KernelError::InvalidInput(format!("{id}: {what}"))
}

fn rational(id: &str, value: f64) -> KernelResult<Rational> {
    let decimal = Decimal::from_f64(value).ok_or_else(|| invalid(id, "a value is not a number"))?;
    Rational::parse(decimal.as_str()).map_err(|e| KernelError::InvalidInput(e.to_string()))
}

/// A rational as a number: exactly when it terminates within fifteen digits, else the
/// nearest double.
fn number(value: &Rational) -> f64 {
    value
        .to_decimal_exact()
        .and_then(|text| Decimal::parse(&text))
        .map_or_else(|| value.to_f64_nearest(), |decimal| decimal.value())
}

/// A length the app holds as a decimal, exactly.
fn exact(value: &Decimal) -> KernelResult<Rational> {
    Rational::parse(value.as_str()).map_err(|e| KernelError::InvalidInput(e.to_string()))
}

/// A file's exact length as the app holds one, or `None` when it has more digits than
/// a decimal keeps.
fn decimal(value: &Rational) -> Option<Decimal> {
    value.to_decimal_exact().and_then(|text| Decimal::parse(&text))
}

fn vector(id: &str, value: [f64; 3]) -> KernelResult<[Rational; 3]> {
    let [x, y, z] = value;
    Ok([rational(id, x)?, rational(id, y)?, rational(id, z)?])
}

fn vector_back(value: &[Rational; 3]) -> [f64; 3] {
    value.each_ref().map(number)
}

fn material(value: MaterialCondition) -> Option<cx::MaterialCondition> {
    match value {
        MaterialCondition::Regardless => None,
        MaterialCondition::Maximum => Some(cx::MaterialCondition::Maximum),
        MaterialCondition::Least => Some(cx::MaterialCondition::Least),
    }
}

fn material_back(value: Option<cx::MaterialCondition>) -> MaterialCondition {
    match value {
        None => MaterialCondition::Regardless,
        Some(cx::MaterialCondition::Maximum) => MaterialCondition::Maximum,
        Some(cx::MaterialCondition::Least) => MaterialCondition::Least,
    }
}

fn segment(value: &PositionSegment) -> KernelResult<cx::PositionSegment> {
    Ok(cx::PositionSegment {
        value_mm: exact(&value.value_mm)?,
        diameter_zone: value.diameter_zone,
        material: material(value.material),
        datums: value
            .datums
            .iter()
            .map(|datum| cx::DatumRef { letter: datum.letter.clone(), material: material(datum.material) })
            .collect(),
    })
}

fn segment_back(value: &cx::PositionSegment) -> Option<PositionSegment> {
    Some(PositionSegment {
        value_mm: decimal(&value.value_mm)?,
        diameter_zone: value.diameter_zone,
        material: material_back(value.material),
        datums: value
            .datums
            .iter()
            .map(|datum| DatumRef { letter: datum.letter.clone(), material: material_back(datum.material) })
            .collect(),
    })
}

/// A position control as a file holds it. A single segment with no projected zone and
/// no datum at a material boundary is a plain position tolerance there.
fn position<F: Clone>(id: &str, control: &PositionControl<F>) -> KernelResult<cx::ItemKind<F>> {
    let frame = match &control.frame {
        PositionFrame::Composite { upper, lower } => {
            cx::PositionFrame::Composite { upper: segment(upper)?, lower: segment(lower)? }
        }
        PositionFrame::Single { segment: only, projected_zone } => {
            let boundary = only.datums.iter().any(|datum| !datum.material.is_regardless());
            if projected_zone.is_none() && !boundary {
                return Ok(cx::ItemKind::Tolerance(cx::GeometricTolerance {
                    characteristic: cx::Characteristic::Position,
                    value: exact(&only.value_mm)?,
                    diameter_zone: only.diameter_zone,
                    material: material(only.material),
                    datums: only.datums.iter().map(|datum| datum.letter.clone()).collect(),
                    features: control.features.clone(),
                }));
            }
            let projected_zone = match projected_zone {
                Some(zone) => Some(cx::ProjectedZone {
                    height_mm: exact(&zone.height_mm)?,
                    direction: vector(id, zone.direction)?,
                    entry_faces: zone.entry_faces.clone(),
                }),
                None => None,
            };
            cx::PositionFrame::Single { segment: segment(only)?, projected_zone }
        }
    };
    Ok(cx::ItemKind::Position(cx::PositionControl { features: control.features.clone(), frame }))
}

fn position_back<F: Clone>(control: &cx::PositionControl<F>) -> Option<PmiKind<F>> {
    let frame = match &control.frame {
        cx::PositionFrame::Composite { upper, lower } => {
            PositionFrame::Composite { upper: segment_back(upper)?, lower: segment_back(lower)? }
        }
        cx::PositionFrame::Single { segment: only, projected_zone } => PositionFrame::Single {
            segment: segment_back(only)?,
            projected_zone: match projected_zone {
                Some(zone) => Some(ProjectedZone {
                    height_mm: decimal(&zone.height_mm)?,
                    direction: vector_back(&zone.direction),
                    entry_faces: zone.entry_faces.clone(),
                }),
                None => None,
            },
        },
    };
    Some(PmiKind::PositionControl(PositionControl { features: control.features.clone(), frame }))
}

fn target<F: Clone>(id: &str, value: &DatumTarget<F>) -> KernelResult<cx::ItemKind<F>> {
    let kind = match &value.kind {
        TargetKind::Point => cx::TargetKind::Point,
        TargetKind::Line { length_mm, direction } => {
            cx::TargetKind::Line { length_mm: exact(length_mm)?, direction: vector(id, *direction)? }
        }
        TargetKind::Area { area: TargetArea::Circular { diameter_mm } } => {
            cx::TargetKind::Area(cx::TargetArea::Circular { diameter_mm: exact(diameter_mm)? })
        }
        TargetKind::Area { area: TargetArea::Rectangular { length_mm, width_mm, direction } } => {
            cx::TargetKind::Area(cx::TargetArea::Rectangular {
                length_mm: exact(length_mm)?,
                width_mm: exact(width_mm)?,
                direction: vector(id, *direction)?,
            })
        }
    };
    Ok(cx::ItemKind::DatumTarget(cx::DatumTarget {
        datum: value.datum.clone(),
        number: value.number,
        face: value.face.clone(),
        point_mm: vector(id, value.point_mm)?,
        kind,
    }))
}

fn target_back<F: Clone>(value: &cx::DatumTarget<F>) -> Option<PmiKind<F>> {
    let kind = match &value.kind {
        cx::TargetKind::Point => TargetKind::Point,
        cx::TargetKind::Line { length_mm, direction } => {
            TargetKind::Line { length_mm: decimal(length_mm)?, direction: vector_back(direction) }
        }
        cx::TargetKind::Area(cx::TargetArea::Circular { diameter_mm }) => {
            TargetKind::Area { area: TargetArea::Circular { diameter_mm: decimal(diameter_mm)? } }
        }
        cx::TargetKind::Area(cx::TargetArea::Rectangular { length_mm, width_mm, direction }) => TargetKind::Area {
            area: TargetArea::Rectangular {
                length_mm: decimal(length_mm)?,
                width_mm: decimal(width_mm)?,
                direction: vector_back(direction),
            },
        },
    };
    Some(PmiKind::DatumTarget(DatumTarget {
        datum: value.datum.clone(),
        number: value.number,
        face: value.face.clone(),
        point_mm: vector_back(&value.point_mm),
        kind,
    }))
}

/// A hole as a file holds it: its pilot diameter, with the head sizes and the drill
/// depth the caller measured on the body. A hole with neither a head nor a depth is a
/// plain diameter there.
fn hole<F: Clone>(id: &str, item: &PmiKind<F>, measured: &HoleNominals) -> KernelResult<cx::ItemKind<F>> {
    let PmiKind::Hole { pilot, head, tolerance, through, drill_depth, thread } = item else {
        return Err(invalid(id, "the item is not a hole"));
    };
    let stated_head = match (head.as_ref().map(|head| head.kind), measured.head) {
        (None, _) => None,
        (Some(HoleHeadKind::Counterbore), Some(HoleHeadNominals::Counterbore { diameter_mm, depth_mm })) => {
            Some(cx::HoleHead::Counterbore { diameter: rational(id, diameter_mm)?, depth: rational(id, depth_mm)? })
        }
        (Some(HoleHeadKind::Countersink), Some(HoleHeadNominals::Countersink { diameter_mm, included_angle_deg })) => {
            Some(cx::HoleHead::Countersink {
                diameter: rational(id, diameter_mm)?,
                included_angle: rational(id, included_angle_deg)?,
            })
        }
        (Some(_), _) => return Err(invalid(id, "the hole's head could not be measured on the body")),
    };
    let drill_depth = match (through, drill_depth, measured.drill_depth_mm) {
        (true, _, _) => None,
        (false, Some(stated), _) => Some(exact(stated)?),
        (false, None, Some(depth)) => Some(rational(id, depth)?),
        (false, None, None) => return Err(invalid(id, "the hole's depth could not be measured on the body")),
    };
    let thread_depth = match thread.as_ref().and_then(|thread| thread.depth.as_ref()) {
        Some(depth) => Some(exact(depth)?),
        None => None,
    };
    let compound = stated_head.is_some() || drill_depth.is_some() || thread_depth.is_some();
    let mut features = vec![pilot.clone()];
    features.extend(head.iter().map(|head| head.faces.clone()));
    Ok(cx::ItemKind::Size(cx::Size {
        kind: if compound {
            cx::SizeKind::Hole(Box::new(cx::HoleSize { head: stated_head, drill_depth, thread_depth }))
        } else {
            cx::SizeKind::Diameter
        },
        features,
        limits: limits(id, *tolerance)?,
        through: *through,
        thread: thread.as_ref().map(|thread| thread.designation.clone()),
        nominal: None,
    }))
}

/// A file's compound hole in the app's types. The head sizes the file states are left
/// out, as every nominal is: the part measures its own. The depths stay, as stated.
fn hole_back<F: Clone>(size: &cx::Size<F>, stated: &cx::HoleSize) -> Option<PmiKind<F>> {
    let (pilot, head) = match (size.features.as_slice(), &stated.head) {
        ([pilot], None) => (pilot, None),
        ([pilot, faces], Some(head)) => {
            let kind = match head {
                cx::HoleHead::Counterbore { .. } => HoleHeadKind::Counterbore,
                cx::HoleHead::Countersink { .. } => HoleHeadKind::Countersink,
            };
            (pilot, Some(HoleHead { kind, faces: faces.clone() }))
        }
        _ => return None,
    };
    let depth = |value: &Option<Rational>| match value {
        Some(value) => decimal(value).map(Some),
        None => Some(None),
    };
    let thread = match &size.thread {
        Some(designation) => Some(HoleThread { designation: designation.clone(), depth: depth(&stated.thread_depth)? }),
        None if stated.thread_depth.is_some() => return None,
        None => None,
    };
    Some(PmiKind::Hole {
        pilot: pilot.clone(),
        head,
        tolerance: limits_back(&size.limits)?,
        through: size.through,
        drill_depth: depth(&stated.drill_depth)?,
        thread,
    })
}

fn characteristic(value: GdtCharacteristic) -> cx::Characteristic {
    match value {
        GdtCharacteristic::Angularity => cx::Characteristic::Angularity,
        GdtCharacteristic::CircularRunout => cx::Characteristic::CircularRunout,
        // On the faces of a part the feature is an axis, so the tolerance is coaxiality.
        GdtCharacteristic::Concentricity => cx::Characteristic::Coaxiality,
        GdtCharacteristic::Cylindricity => cx::Characteristic::Cylindricity,
        GdtCharacteristic::Flatness => cx::Characteristic::Flatness,
        GdtCharacteristic::ProfileOfLine => cx::Characteristic::LineProfile,
        GdtCharacteristic::Parallelism => cx::Characteristic::Parallelism,
        GdtCharacteristic::Perpendicularity => cx::Characteristic::Perpendicularity,
        GdtCharacteristic::Position => cx::Characteristic::Position,
        GdtCharacteristic::Circularity => cx::Characteristic::Roundness,
        GdtCharacteristic::Straightness => cx::Characteristic::Straightness,
        GdtCharacteristic::ProfileOfSurface => cx::Characteristic::SurfaceProfile,
        GdtCharacteristic::Symmetry => cx::Characteristic::Symmetry,
        GdtCharacteristic::TotalRunout => cx::Characteristic::TotalRunout,
    }
}

fn characteristic_back(value: cx::Characteristic) -> GdtCharacteristic {
    match value {
        cx::Characteristic::Angularity => GdtCharacteristic::Angularity,
        cx::Characteristic::CircularRunout => GdtCharacteristic::CircularRunout,
        cx::Characteristic::Coaxiality | cx::Characteristic::Concentricity => GdtCharacteristic::Concentricity,
        cx::Characteristic::Cylindricity => GdtCharacteristic::Cylindricity,
        cx::Characteristic::Flatness => GdtCharacteristic::Flatness,
        cx::Characteristic::LineProfile => GdtCharacteristic::ProfileOfLine,
        cx::Characteristic::Parallelism => GdtCharacteristic::Parallelism,
        cx::Characteristic::Perpendicularity => GdtCharacteristic::Perpendicularity,
        cx::Characteristic::Position => GdtCharacteristic::Position,
        cx::Characteristic::Roundness => GdtCharacteristic::Circularity,
        cx::Characteristic::Straightness => GdtCharacteristic::Straightness,
        cx::Characteristic::SurfaceProfile => GdtCharacteristic::ProfileOfSurface,
        cx::Characteristic::Symmetry => GdtCharacteristic::Symmetry,
        cx::Characteristic::TotalRunout => GdtCharacteristic::TotalRunout,
    }
}

fn at(value: At) -> cx::At {
    match value {
        At::Feature => cx::At::Feature,
        At::Middle => cx::At::Middle,
        At::Inner => cx::At::Inner,
        At::Outer => cx::At::Outer,
    }
}

fn at_back(value: cx::At) -> At {
    match value {
        cx::At::Feature => At::Feature,
        cx::At::Middle => At::Middle,
        cx::At::Inner => At::Inner,
        cx::At::Outer => At::Outer,
    }
}

fn limits(id: &str, value: Tolerance) -> KernelResult<Option<cx::Limits>> {
    Ok(match value {
        Tolerance::None => None,
        Tolerance::Basic => Some(cx::Limits::Basic),
        Tolerance::Fit { class } => {
            Some(cx::Limits::Fit { deviation: class.deviation().to_owned(), grade: class.grade().to_owned() })
        }
        Tolerance::Symmetric { .. } | Tolerance::Deviation { .. } | Tolerance::Limits { .. } => {
            let (upper, lower) = value.deviations().unwrap_or_default();
            Some(cx::Limits::Deviations { upper: rational(id, upper)?, lower: rational(id, lower)? })
        }
    })
}

/// A file's limits as a tolerance, or `None` for a class the app does not write.
fn limits_back(value: &Option<cx::Limits>) -> Option<Tolerance> {
    Some(match value {
        None => Tolerance::None,
        Some(cx::Limits::Basic) => Tolerance::Basic,
        Some(cx::Limits::Fit { deviation, grade }) => {
            Tolerance::Fit { class: FitClass::parse(&format!("{deviation}{grade}"))? }
        }
        Some(cx::Limits::Deviations { upper, lower }) => {
            let (upper, lower) = (number(upper), number(lower));
            if upper > 0.0 && lower == -upper {
                Tolerance::Symmetric { value: upper }
            } else {
                Tolerance::Deviation { upper, lower }
            }
        }
    })
}

fn location<F: Clone>(
    id: &str,
    from: &Anchor<F>,
    to: &Anchor<F>,
    tolerance: Tolerance,
) -> KernelResult<cx::ItemKind<F>> {
    Ok(cx::ItemKind::Location(cx::Location {
        from: cx::Anchor { feature: from.feature.clone(), at: at(from.at) },
        to: cx::Anchor { feature: to.feature.clone(), at: at(to.at) },
        limits: limits(id, tolerance)?,
        nominal: None,
    }))
}

/// The items a file holds for one of the app's: one, or three for a slot. Nominal
/// values are left out: Catallax measures them. With `holes`, a hole is written with
/// what the caller measured for it; without, it is its pilot diameter alone, which is
/// all a measurement of nominals asks of it.
fn file_items<F: Clone>(
    item: &PmiItem<F>,
    holes: Option<&BTreeMap<String, HoleNominals>>,
) -> KernelResult<Vec<cx::Item<F>>> {
    let id = item.id.as_str();
    let one = |kind| Ok(vec![cx::Item { id: id.to_owned(), kind }]);
    match &item.kind {
        PmiKind::Datum { letter, feature } => {
            one(cx::ItemKind::Datum(cx::Datum { letter: letter.clone(), feature: feature.clone() }))
        }
        PmiKind::Size { size, features, tolerance, through, thread, .. } => one(cx::ItemKind::Size(cx::Size {
            kind: match size {
                SizeKind::Diameter => cx::SizeKind::Diameter,
                SizeKind::Radius => cx::SizeKind::Radius,
            },
            features: features.clone(),
            limits: limits(id, *tolerance)?,
            through: *through,
            thread: thread.clone(),
            nominal: None,
        })),
        PmiKind::Hole { pilot, .. } => match holes {
            None => one(cx::ItemKind::Size(cx::Size {
                kind: cx::SizeKind::Diameter,
                features: vec![pilot.clone()],
                limits: None,
                through: false,
                thread: None,
                nominal: None,
            })),
            Some(holes) => {
                let measured =
                    holes.get(id).ok_or_else(|| invalid(id, "the hole could not be measured on the body"))?;
                one(hole(id, &item.kind, measured)?)
            }
        },
        PmiKind::Location { from, to, tolerance, .. } => one(location(id, from, to, *tolerance)?),
        PmiKind::Slot { flats, ends, tolerance } => {
            let end = |feature: &Vec<F>, at| Anchor { feature: feature.clone(), at };
            Ok(vec![
                cx::Item {
                    id: part_name(id, SLOT_LENGTH),
                    kind: location(id, &end(&ends[0], At::Outer), &end(&ends[1], At::Outer), *tolerance)?,
                },
                cx::Item {
                    id: part_name(id, SLOT_WIDTH),
                    kind: location(id, &end(&flats[0], At::Feature), &end(&flats[1], At::Feature), *tolerance)?,
                },
                cx::Item {
                    id: part_name(id, SLOT_RADIUS),
                    kind: cx::ItemKind::Size(cx::Size {
                        kind: cx::SizeKind::Radius,
                        features: ends.to_vec(),
                        limits: None,
                        through: false,
                        thread: None,
                        nominal: None,
                    }),
                },
            ])
        }
        PmiKind::Width { flats, tolerance } => {
            one(cx::ItemKind::Width { flats: flats.clone(), limits: limits(id, *tolerance)?, nominal: None })
        }
        // The first side is the reference side: the setback is measured along it.
        PmiKind::Chamfer { bevel, sides } => {
            one(cx::ItemKind::Chamfer { bevel: bevel.clone(), sides: sides.clone(), nominal: None })
        }
        PmiKind::EdgeBreak { bevel, sides, min_mm, max_mm } => one(cx::ItemKind::EdgeBreak {
            bevel: bevel.clone(),
            sides: sides.clone(),
            min_mm: exact(min_mm)?,
            max_mm: exact(max_mm)?,
            nominal: None,
        }),
        PmiKind::BasicAngle { planes } => one(cx::ItemKind::BasicAngle { planes: planes.clone(), nominal: None }),
        PmiKind::DatumTarget(value) => one(target(id, value)?),
        PmiKind::PositionControl(control) => {
            if control.frame.segments().any(|segment| segment.datums.iter().any(|d| d.letter.contains('-'))) {
                return Err(KernelError::cannot(
                    "A common datum such as A-B cannot be written to a STEP file",
                    KEEP_ON_DRAWING,
                ));
            }
            one(position(id, control)?)
        }
        PmiKind::Knurl { designation, face } => {
            one(cx::ItemKind::Knurl { designation: designation.clone(), feature: vec![face.clone()] })
        }
        PmiKind::FaceNote { text, face } => {
            one(cx::ItemKind::FaceNote { text: text.clone(), feature: vec![face.clone()] })
        }
        PmiKind::Gdt { characteristic: which, tolerance, diameter, material, datums, features } => {
            if datums.iter().any(|datum| !datum.material.is_regardless() || datum.letter.contains('-')) {
                return Err(KernelError::cannot(
                    "A datum with a material condition or a common datum cannot be written to a STEP file",
                    KEEP_ON_DRAWING,
                ));
            }
            one(cx::ItemKind::Tolerance(cx::GeometricTolerance {
                characteristic: characteristic(*which),
                value: rational(id, *tolerance)?,
                diameter_zone: *diameter,
                material: self::material(*material),
                datums: datums.iter().map(|datum| datum.letter.clone()).collect(),
                features: features.clone(),
            }))
        }
        PmiKind::SurfaceFinish { text, process, method, lay, allowance, all_around, feature } => {
            if !method.is_empty() || lay.is_some() || !allowance.is_empty() || *all_around {
                return Err(KernelError::cannot(
                    "A finish with a method, a lay or an allowance cannot be written to a STEP file",
                    KEEP_ON_DRAWING,
                ));
            }
            let (parameter, value) = roughness(text)
                .ok_or_else(|| invalid(id, "the finish must read as a parameter and a value, such as Ra 1.6"))?;
            one(cx::ItemKind::Texture(cx::SurfaceTexture {
                parameter: parameter.to_owned(),
                value: Rational::parse(value.as_str()).map_err(|e| KernelError::InvalidInput(e.to_string()))?,
                process: match process {
                    SurfaceProcess::Any => cx::Process::Any,
                    SurfaceProcess::Removal => cx::Process::Removal,
                    SurfaceProcess::NoRemoval => cx::Process::NoRemoval,
                },
                feature: feature.clone(),
            }))
        }
    }
}

/// The app's information as a file holds it, and how many file items each of the
/// app's became.
fn to_catallax<F: Clone>(
    pmi: &Pmi<F>,
    holes: Option<&BTreeMap<String, HoleNominals>>,
) -> KernelResult<(cx::Pmi<F>, Vec<usize>)> {
    let mut items = Vec::with_capacity(pmi.items.len());
    let mut counts = Vec::with_capacity(pmi.items.len());
    for item in &pmi.items {
        let held = file_items(item, holes)?;
        counts.push(held.len());
        items.extend(held);
    }
    let part = cx::PartNotes {
        standard: pmi.part.standard.map(|standard| match standard {
            DimensioningStandard::AsmeY14_5_2018 => cx::DimensioningStandard::AsmeY14_5_2018,
        }),
        general_tolerance: pmi.part.general_tolerance.clone(),
        material: pmi.part.material.clone(),
        notes: pmi.part.notes.clone(),
    };
    Ok((cx::Pmi { items, part, views: Vec::new() }, counts))
}

/// One of a file's items in the app's types, or `None` when a value of it has no form
/// the app writes.
fn app_item<F: Clone>(item: &cx::Item<F>) -> Option<PmiItem<F>> {
    let kind = match &item.kind {
        cx::ItemKind::Datum(datum) => PmiKind::Datum { letter: datum.letter.clone(), feature: datum.feature.clone() },
        cx::ItemKind::Size(size) => PmiKind::Size {
            size: match &size.kind {
                cx::SizeKind::Diameter => SizeKind::Diameter,
                cx::SizeKind::Radius => SizeKind::Radius,
                cx::SizeKind::Hole(stated) => {
                    return Some(PmiItem { id: item.id.clone(), kind: hole_back(size, stated)? });
                }
            },
            features: size.features.clone(),
            tolerance: limits_back(&size.limits)?,
            through: size.through,
            thread: size.thread.clone(),
            nominal: size.nominal.as_ref().map(number),
        },
        cx::ItemKind::Location(location) => PmiKind::Location {
            from: Anchor { feature: location.from.feature.clone(), at: at_back(location.from.at) },
            to: Anchor { feature: location.to.feature.clone(), at: at_back(location.to.at) },
            tolerance: limits_back(&location.limits)?,
            nominal: location.nominal.as_ref().map(number),
        },
        cx::ItemKind::Tolerance(tolerance) => PmiKind::Gdt {
            characteristic: characteristic_back(tolerance.characteristic),
            tolerance: number(&tolerance.value),
            diameter: tolerance.diameter_zone,
            material: material_back(tolerance.material),
            datums: tolerance.datums.iter().map(|letter| DatumRef::new(letter)).collect(),
            features: tolerance.features.clone(),
        },
        cx::ItemKind::Texture(texture) => PmiKind::SurfaceFinish {
            text: format!("{} {}", texture.parameter, Decimal::from_f64(number(&texture.value))?),
            process: match texture.process {
                cx::Process::Any => SurfaceProcess::Any,
                cx::Process::Removal => SurfaceProcess::Removal,
                cx::Process::NoRemoval => SurfaceProcess::NoRemoval,
            },
            method: String::new(),
            lay: None,
            allowance: String::new(),
            all_around: false,
            feature: texture.feature.clone(),
        },
        // The value a file states for one of these is not kept: the part measures its
        // own, on the faces the item names. An edge break's bounds are requirements,
        // not measurements, and stay as the file states them.
        cx::ItemKind::Width { flats, limits, .. } => {
            PmiKind::Width { flats: flats.clone(), tolerance: limits_back(limits)? }
        }
        cx::ItemKind::Chamfer { bevel, sides, .. } => PmiKind::Chamfer { bevel: bevel.clone(), sides: sides.clone() },
        cx::ItemKind::EdgeBreak { bevel, sides, min_mm, max_mm, .. } => PmiKind::EdgeBreak {
            bevel: bevel.clone(),
            sides: sides.clone(),
            min_mm: decimal(min_mm)?,
            max_mm: decimal(max_mm)?,
        },
        cx::ItemKind::BasicAngle { planes, .. } => PmiKind::BasicAngle { planes: planes.clone() },
        cx::ItemKind::DatumTarget(value) => target_back(value)?,
        cx::ItemKind::Position(control) => position_back(control)?,
        // The app attaches a note or a knurl to one face.
        cx::ItemKind::FaceNote { text, feature } => match feature.as_slice() {
            [face] => PmiKind::FaceNote { text: text.clone(), face: face.clone() },
            _ => return None,
        },
        cx::ItemKind::Knurl { designation, feature } => match feature.as_slice() {
            [face] => PmiKind::Knurl { designation: designation.clone(), face: face.clone() },
            _ => return None,
        },
    };
    Some(PmiItem { id: item.id.clone(), kind })
}

fn same_faces<F: PartialEq>(a: &[F], b: &[F]) -> bool {
    a.len() == b.len() && a.iter().all(|face| b.contains(face))
}

/// The slot the three dimensions named after `id` make, when they are a slot's: a
/// length over two round ends, a width between two flats under the same tolerance, and
/// the radius of those ends.
fn slot<F: Clone + PartialEq>(id: &str, items: &[PmiItem<F>]) -> Option<PmiItem<F>> {
    let part = |name: &str| items.iter().find(|item| item.id == part_name(id, name)).map(|item| &item.kind);
    let PmiKind::Location { from: first, to: second, tolerance, .. } = part(SLOT_LENGTH)? else { return None };
    let PmiKind::Location { from: low, to: high, tolerance: across, .. } = part(SLOT_WIDTH)? else { return None };
    let PmiKind::Size { size: SizeKind::Radius, features, tolerance: Tolerance::None, through: false, .. } =
        part(SLOT_RADIUS)?
    else {
        return None;
    };
    let round = first.at == At::Outer && second.at == At::Outer;
    let flat = low.at == At::Feature && high.at == At::Feature;
    let ends = features.len() == 2
        && features.iter().any(|feature| same_faces(feature, &first.feature))
        && features.iter().any(|feature| same_faces(feature, &second.feature));
    (round && flat && ends && tolerance == across).then(|| PmiItem {
        id: id.to_owned(),
        kind: PmiKind::Slot {
            flats: [low.feature.clone(), high.feature.clone()],
            ends: [first.feature.clone(), second.feature.clone()],
            tolerance: *tolerance,
        },
    })
}

/// A file's information in the app's types: slots put back together, and the names of
/// the items whose values the app has no form for.
fn from_catallax<F: Clone + PartialEq>(pmi: &cx::Pmi<F>) -> (Pmi<F>, Vec<String>) {
    let mut lost = Vec::new();
    let mut read = Vec::with_capacity(pmi.items.len());
    for item in &pmi.items {
        match app_item(item) {
            Some(item) => read.push(item),
            None => lost.push(item.id.clone()),
        }
    }
    let mut items: Vec<PmiItem<F>> = Vec::with_capacity(read.len());
    for item in &read {
        let Some((id, _)) = item.id.rsplit_once('/') else {
            items.push(item.clone());
            continue;
        };
        match slot(id, &read) {
            Some(slot) if !items.iter().any(|placed| placed.id == slot.id) => items.push(slot),
            Some(_) => {}
            None => items.push(item.clone()),
        }
    }
    let part = PartNotes {
        standard: pmi.part.standard.map(|standard| match standard {
            cx::DimensioningStandard::AsmeY14_5_2018 => DimensioningStandard::AsmeY14_5_2018,
        }),
        general_tolerance: pmi.part.general_tolerance.clone(),
        material: pmi.part.material.clone(),
        notes: pmi.part.notes.clone(),
    };
    (Pmi { items, part }, lost)
}

/// A body whose faces the STEP writer cannot attach information to.
pub(super) fn no_information() -> KernelError {
    KernelError::cannot("The STEP file of this body cannot hold tolerances and notes", KEEP_ON_DRAWING)
}

/// What a refusal of the PMI writer means to the app: information that does not fit
/// the part is the caller's to correct, and a body the writer cannot name faces on is
/// not supported yet.
pub(super) fn error(query: &str, refusal: Refusal) -> KernelError {
    match refusal.code {
        "step.pmi-invalid" | "step.pmi-not-measurable" | "step.pmi-face-not-written" => {
            KernelError::InvalidInput(refusal.detail)
        }
        "step.pmi-unsupported-body" => no_information(),
        _ => crate::query_error(query, refusal),
    }
}

/// The app's information as a file holds it, on the faces of this solid's model, and
/// how many file items each of the app's became.
fn held(
    view: &ModelBody<'_>,
    body: BodyId,
    pmi: &Pmi<FaceId>,
    holes: Option<&BTreeMap<String, HoleNominals>>,
) -> KernelResult<(cx::Pmi<catallax_topology::FaceId>, Vec<usize>)> {
    let named = pmi.try_map(|_, face| view.engine_face(*face).ok_or(KernelError::UnknownFace { body, face: *face }))?;
    to_catallax(&named, holes)
}

/// The nominals the part states, by the name of the dimension that has each in a file.
fn stated_nominals(pmi: &PmiForStep) -> BTreeMap<String, f64> {
    let named = |(id, values): (&String, &Vec<f64>)| {
        let slot = pmi.pmi.items.iter().any(|item| item.id == *id && matches!(item.kind, PmiKind::Slot { .. }));
        let names = if slot {
            [SLOT_LENGTH, SLOT_WIDTH, SLOT_RADIUS].iter().map(|part| part_name(id, part)).collect()
        } else {
            vec![id.clone()]
        };
        names.into_iter().zip(values.clone()).collect::<Vec<_>>()
    };
    pmi.stated.iter().flat_map(named).collect()
}

/// Puts the nominals the part states in the file `text`, which the writer just wrote with the
/// ones it measured: in each dimension's own value record, and in the string that says the
/// dimension in words. Read back, the file has to state them.
pub(super) fn state_nominals(text: String, pmi: &PmiForStep) -> KernelResult<String> {
    let stated = stated_nominals(pmi);
    if stated.is_empty() {
        return Ok(text);
    }
    let read = |text: &str| {
        catallax_import::read_step_pmi(text.as_bytes())
            .map_err(|e| KernelError::InvalidInput(format!("The written STEP file could not be read: {e:?}")))
    };
    let sources = read(&text)?.sources;
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect();
    for (name, value) in &stated {
        let lost = || invalid(name, "its design size could not be written to the STEP file");
        let value = Decimal::from_f64(*value).ok_or_else(lost)?;
        restate(&mut lines, sources.get(name).ok_or_else(lost)?, &value).ok_or_else(lost)?;
    }
    let text = lines.concat();
    let written = read(&text)?.pmi;
    for (name, value) in &stated {
        let item = written.items.iter().find(|item| item.id == *name);
        let nominal = item.and_then(|item| match &item.kind {
            cx::ItemKind::Size(size) => size.nominal.as_ref(),
            cx::ItemKind::Location(location) => location.nominal.as_ref(),
            cx::ItemKind::Width { nominal, .. } => nominal.as_ref(),
            _ => None,
        });
        if nominal != Some(&rational(name, *value)?) {
            return Err(invalid(name, "its design size could not be written to the STEP file"));
        }
    }
    Ok(text)
}

/// Gives the dimension record `dimension`, such as `#412`, the nominal `value`. The writer puts
/// each record on a line of its own and gives each dimension its own value.
fn restate(lines: &mut [String], dimension: &str, value: &Decimal) -> Option<()> {
    // The one record of the type `kind` that starts or ends its fields with the reference `with`.
    let find = |lines: &[String], kind: &str, with: &str| {
        let holds = |line: &String| {
            let fields = line.split_once('=').and_then(|(_, record)| record.strip_prefix(kind)?.strip_prefix('('));
            fields.is_some_and(|fields| {
                fields.starts_with(&format!("{with},")) || fields.trim_end().ends_with(&format!(",{with});"))
            })
        };
        lines.iter().position(holds)
    };
    let record = |lines: &[String], id: &str| lines.iter().position(|line| line.starts_with(&format!("{id}=")));
    // The first record a list in `line` names, and the reference its last field is.
    let listed = |line: &str| line.split_once("(#")?.1.split([',', ')']).next().map(|id| format!("#{id}"));
    let second = |line: &str| Some(line.split_once(',')?.1.split(')').next()?.to_owned());

    let characteristic = find(lines, "DIMENSIONAL_CHARACTERISTIC_REPRESENTATION", dimension)?;
    let representation = record(lines, &second(&lines[characteristic])?)?;
    let measure = record(lines, &listed(&lines[representation])?)?;
    const VALUE: &str = "POSITIVE_LENGTH_MEASURE(";
    let (before, rest) = lines[measure].split_once(VALUE)?;
    let (old, after) = rest.split_once(')')?;
    let point = if value.as_str().contains('.') { "" } else { "." };
    let said = old.trim_end_matches('.').to_owned();
    lines[measure] = format!("{before}{VALUE}{value}{point}){after}");

    // A distance also has a string that says it, such as `DIM\w15±0.1` or `DIM\w[25]`.
    if let Some(property) = find(lines, "PROPERTY_DEFINITION", dimension) {
        let id = lines[property].split('=').next()?.to_owned();
        let link = find(lines, "PROPERTY_DEFINITION_REPRESENTATION", &id)?;
        let representation = record(lines, &second(&lines[link])?)?;
        let words = record(lines, &listed(&lines[representation])?)?;
        let at = lines[words].find("DIM").and_then(|at| Some(at + lines[words][at..].find(&said)?))?;
        lines[words].replace_range(at..at + said.len(), value.as_str());
    }
    Some(())
}

/// A view's camera as a file states it. A file states `up` square to `direction`
/// exactly, so what rounding left of `up` along `direction` is taken off in exact
/// arithmetic.
fn camera(view: &str, camera: &StepCamera) -> KernelResult<cx::Camera> {
    let direction = vector(view, camera.direction)?;
    let up = vector(view, camera.up)?;
    let dot = |a: &[Rational; 3], b: &[Rational; 3]| (0..3).fold(Rational::zero(), |sum, i| &sum + &(&a[i] * &b[i]));
    let along = dot(&direction, &direction)
        .recip()
        .map(|inverse| &dot(&up, &direction) * &inverse)
        .ok_or_else(|| invalid(view, "the view's camera has no direction"))?;
    let up = [0, 1, 2].map(|i| &up[i] - &(&along * &direction[i]));
    Ok(cx::Camera {
        eye: vector(view, camera.eye)?,
        direction,
        up,
        distance: rational(view, camera.distance)?,
        window: [rational(view, camera.window[0])?, rational(view, camera.window[1])?],
        perspective: camera.perspective,
    })
}

/// The app's information for a file, on the faces of this solid's model, with its saved
/// views, and what each view draws. A file draws the callout of a datum, a position
/// tolerance, a surface finish and a diameter with a fit and no design size of its own; a
/// view's other items are named as not drawn and stay in the file as requirements on their faces.
pub(super) fn on_model(
    view: &ModelBody<'_>,
    body: BodyId,
    pmi: &PmiForStep,
) -> KernelResult<(cx::Pmi<catallax_topology::FaceId>, Vec<StepViewWritten>)> {
    let (mut held, _) = held(view, body, &pmi.pmi, Some(&pmi.holes))?;
    // The writer draws a size's callout with what it measured, so one that states another nominal
    // is not drawn.
    let apart = |item: &cx::Item<_>| matches!(item.kind, cx::ItemKind::Size(_)) && pmi.stated.contains_key(&item.id);
    let mut written = Vec::with_capacity(pmi.views.len());
    for view in &pmi.views {
        let (mut drawn, mut not_drawn) = (Vec::new(), Vec::new());
        for id in &view.items {
            let has_callout = held.items.iter().any(|item| item.id == *id && item.kind.has_callout() && !apart(item));
            let list = if has_callout { &mut drawn } else { &mut not_drawn };
            if !list.contains(id) {
                list.push(id.clone());
            }
        }
        held.views.push(cx::SavedView {
            name: view.name.clone(),
            camera: camera(&view.name, &view.camera)?,
            items: drawn.clone(),
        });
        written.push(StepViewWritten { name: view.name.clone(), drawn, not_drawn });
    }
    Ok((held, written))
}

/// Writes a body with its manufacturing information as STEP, with the report the body's
/// accuracy states.
pub(super) fn export_step(
    view: &ModelBody<'_>,
    body: BodyId,
    options: &StepOptions,
    pmi: &PmiForStep,
    accuracy: (bool, Option<ApproximateStep>),
) -> KernelResult<StepExport> {
    if !options.tolerance.is_finite() || options.tolerance <= 0.0 {
        return Err(KernelError::InvalidInput(format!(
            "the STEP tolerance is {} mm; it must be more than zero",
            options.tolerance
        )));
    }
    let tolerance =
        Rational::parse(&options.tolerance.to_string()).map_err(|e| KernelError::InvalidInput(e.to_string()))?;
    let catallax_options = catallax_step::StepOptions {
        product_name: options.product_name.clone(),
        curve_tolerance: tolerance.clone(),
        ..catallax_step::StepOptions::default()
    };
    let (on_model, views) = on_model(view, body, pmi)?;
    let mut bytes = Vec::new();
    let wanted = wanted_faces(view, pmi);
    let mut numbers = crate::step::FaceNumbers::new();
    let answer = numerical("export_step", |dec| {
        let numbers = (!wanted.is_empty()).then_some(&mut numbers);
        let (model, body) = (view.model, view.body);
        crate::step::write_with_pmi(model, body, &catallax_options, &on_model, numbers, dec, &mut bytes)
    })
    .map_err(|e| error("export_step", e))?;
    let text = String::from_utf8(bytes).map_err(|e| KernelError::QueryFailed {
        query: "export_step".into(),
        code: 0,
        message: e.to_string(),
    })?;
    let text = state_nominals(text, pmi)?;
    let report = answer.value;
    let max_deviation = report.max_deviation.to_decimal_bounds(40).1;
    let (tolerant, approximate) = accuracy;
    Ok(StepExport {
        text,
        report: StepReport {
            max_deviation_mm: crate::step::f64_up(&report.max_deviation),
            max_deviation,
            fit_mm: 0.0,
            within_tolerance: false,
            solids: report.solids,
            faces: report.faces,
            edges: report.edges,
            vertices: report.vertices,
            fitted_curves: report.approximated_curves,
            added_vertices: report.added_vertices,
            added_edges: report.added_edges,
            removed_faces: report.regularizations.iter().map(|r| r.removed_faces).sum(),
            removed_edges: report.regularizations.iter().map(|r| r.removed_edges).sum(),
            warnings: answer.marks.iter().map(|m| format!("{}: {}", m.code, m.detail)).collect(),
            approximate,
            tolerant,
        },
        views,
        faces: numbered(&wanted, &numbers),
    })
}

/// The wanted faces of the body, each with the face of its model.
pub(super) fn wanted_faces(view: &ModelBody<'_>, pmi: &PmiForStep) -> Vec<(FaceId, catallax_topology::FaceId)> {
    pmi.faces_wanted.iter().filter_map(|&face| Some((face, view.engine_face(face)?))).collect()
}

/// Each wanted face with what it was written as.
pub(super) fn numbered(
    wanted: &[(FaceId, catallax_topology::FaceId)],
    numbers: &crate::step::FaceNumbers,
) -> Vec<(FaceId, Vec<u64>)> {
    wanted.iter().filter_map(|(face, engine)| Some((*face, numbers.get(engine)?.clone()))).collect()
}

/// The values of every item, measured on the solid: one for a size, a distance, a
/// width, a chamfer's reference setback, an edge break's larger setback or a basic
/// angle in degrees; the length, the width and the end radius for a slot; none for
/// anything else.
pub(super) fn nominals(view: &ModelBody<'_>, body: BodyId, pmi: &Pmi<FaceId>) -> KernelResult<Vec<Vec<f64>>> {
    let (pmi, counts) = held(view, body, pmi, None)?;
    pmi.validate().map_err(|e| error("pmi_nominals", e))?;
    let answer =
        numerical("pmi_nominals", |dec| cx::nominals(view.model, &pmi, dec).map(catallax_numbers::Answer::exact))
            .map_err(|e| error("pmi_nominals", e))?;
    let mut measured = answer.value.into_iter();
    Ok(counts
        .into_iter()
        .map(|count| measured.by_ref().take(count).flatten().map(|real| real.to_f64()).collect())
        .collect())
}

/// Reads a STEP file's manufacturing information. Face keys are the entity names the
/// file's import gives its faces.
pub(super) fn read(source: &[u8]) -> KernelResult<StepPmi> {
    catallax_import::read_step_pmi(source).map(in_app).map_err(unreadable)
}

/// [`read`] for the product definitions `products`, each by itself.
pub(super) fn read_products(source: &[u8], products: &[u64]) -> KernelResult<Vec<StepPmi>> {
    let read = catallax_import::read_step_pmi_of(source, products).map_err(unreadable)?;
    Ok(read.into_iter().map(in_app).collect())
}

fn unreadable(error: catallax_import::ImportRefusal) -> KernelError {
    KernelError::InvalidInput(format!("This STEP file could not be read: {error:?}"))
}

/// The nominal values each dimension of a file states, by the name of the app's item.
fn stated_values(
    file: &cx::Pmi<String>,
    app: &Pmi<String>,
) -> (BTreeMap<String, Vec<f64>>, BTreeMap<String, HoleNominals>) {
    let (mut stated, mut holes) = (BTreeMap::new(), BTreeMap::new());
    let one = |value: &Option<Rational>| value.as_ref().map(|value| vec![number(value)]);
    for item in &file.items {
        let values = match &item.kind {
            cx::ItemKind::Size(size) => match (&size.kind, &size.nominal) {
                (cx::SizeKind::Hole(stated), Some(pilot)) => {
                    let head = stated.head.as_ref().map(|head| match head {
                        cx::HoleHead::Counterbore { diameter, depth } => {
                            HoleHeadNominals::Counterbore { diameter_mm: number(diameter), depth_mm: number(depth) }
                        }
                        cx::HoleHead::Countersink { diameter, included_angle } => HoleHeadNominals::Countersink {
                            diameter_mm: number(diameter),
                            included_angle_deg: number(included_angle),
                        },
                    });
                    let nominals = HoleNominals {
                        pilot_diameter_mm: number(pilot),
                        head,
                        drill_depth_mm: stated.drill_depth.as_ref().map(number),
                    };
                    holes.insert(item.id.clone(), nominals);
                    None
                }
                _ => one(&size.nominal),
            },
            cx::ItemKind::Location(location) => one(&location.nominal),
            cx::ItemKind::Width { nominal, .. }
            | cx::ItemKind::EdgeBreak { nominal, .. }
            | cx::ItemKind::BasicAngle { nominal, .. } => one(nominal),
            cx::ItemKind::Chamfer { nominal, .. } => {
                nominal.as_ref().map(|nominal| vec![number(&nominal.setback_mm), number(&nominal.angle_deg)])
            }
            _ => None,
        };
        if let Some(values) = values {
            stated.insert(item.id.clone(), values);
        }
    }
    // A slot is three dimensions in a file and one item here, with its three values.
    for item in app.items.iter().filter(|item| matches!(item.kind, PmiKind::Slot { .. })) {
        let parts = [SLOT_LENGTH, SLOT_WIDTH, SLOT_RADIUS].map(|part| part_name(&item.id, part));
        let values: Vec<f64> = parts.iter().filter_map(|name| stated.remove(name)?.first().copied()).collect();
        if values.len() == parts.len() {
            stated.insert(item.id.clone(), values);
        }
    }
    (stated, holes)
}

/// An assembly's own information as a composed file holds it, each dimension with the
/// nominal the assembly states.
pub(super) fn product_pmi(notes: &StepProductNotes) -> KernelResult<cx::Pmi<PartFace>> {
    let named =
        notes.pmi.try_map(|_, face| Ok::<_, KernelError>(PartFace { definition: face.definition, face: face.face }))?;
    let (mut held, _) = to_catallax(&named, Some(&notes.holes))?;
    let mut values = BTreeMap::new();
    for item in &named.items {
        let Some(stated) = notes.stated.get(&item.id) else { continue };
        if matches!(item.kind, PmiKind::Slot { .. }) {
            for (part, value) in [SLOT_LENGTH, SLOT_WIDTH, SLOT_RADIUS].into_iter().zip(stated) {
                values.insert(part_name(&item.id, part), vec![*value]);
            }
        } else {
            values.insert(item.id.clone(), stated.clone());
        }
    }
    for (name, hole) in &notes.holes {
        values.insert(name.clone(), vec![hole.pilot_diameter_mm]);
    }
    for item in &mut held.items {
        let Some(stated) = values.get(&item.id) else { continue };
        let value = |index: usize| -> KernelResult<Option<Rational>> {
            let Some(value) = stated.get(index) else { return Ok(None) };
            let value = Decimal::from_f64(*value).ok_or_else(|| invalid(&item.id, "a nominal is not a number"))?;
            exact(&value).map(Some)
        };
        match &mut item.kind {
            cx::ItemKind::Size(size) => size.nominal = value(0)?,
            cx::ItemKind::Location(location) => location.nominal = value(0)?,
            cx::ItemKind::Width { nominal, .. }
            | cx::ItemKind::EdgeBreak { nominal, .. }
            | cx::ItemKind::BasicAngle { nominal, .. } => *nominal = value(0)?,
            cx::ItemKind::Chamfer { nominal, .. } => {
                *nominal = value(0)?
                    .zip(value(1)?)
                    .map(|(setback_mm, angle_deg)| cx::ChamferNominal { setback_mm, angle_deg });
            }
            _ => {}
        }
    }
    Ok(held)
}

/// A file's information as the app holds it.
fn in_app(read: catallax_import::StepPmi) -> StepPmi {
    let mut skipped: Vec<SkippedPmi> =
        read.skipped.into_iter().map(|s| SkippedPmi { entity: s.entity, kind: s.kind, reason: s.reason }).collect();
    // An item whose values the app has no form for is left out by name, like any other.
    let (pmi, lost) = from_catallax(&read.pmi);
    let (stated, holes) = stated_values(&read.pmi, &pmi);
    skipped.extend(lost.into_iter().map(|id| SkippedPmi {
        entity: id,
        kind: "value".into(),
        reason: "a value has no form that can be shown".into(),
    }));
    let views = read
        .pmi
        .views
        .iter()
        .map(|view| StepView {
            name: view.name.clone(),
            camera: StepCamera {
                eye: vector_back(&view.camera.eye),
                direction: vector_back(&view.camera.direction),
                up: vector_back(&view.camera.up),
                distance: number(&view.camera.distance),
                window: view.camera.window.each_ref().map(number),
                perspective: view.camera.perspective,
            },
            items: view.items.clone(),
        })
        .collect();
    let graphics = read
        .graphics
        .into_iter()
        .map(|graphic| StepGraphic {
            entity: graphic.entity,
            name: graphic.name,
            kind: graphic.kind,
            text: graphic.text,
            faces: graphic.faces,
            views: graphic.views,
            strokes: graphic.polylines_mm.len(),
        })
        .collect();
    StepPmi { pmi, skipped, views, graphics, sources: read.sources, stated, holes }
}

/// Makes `edits` in the records of a STEP file, one after another, and returns the new
/// bytes. No edits give back the same bytes. A refused edit returns nothing.
pub(super) fn patch(source: &[u8], edits: &[StepPmiEdit]) -> KernelResult<Vec<u8>> {
    let refused = |refusal: Refusal| KernelError::InvalidInput(refusal.detail);
    let mut bytes = catallax_import::patch_step_pmi(source, None).map_err(refused)?;
    for edit in edits {
        let StepPmiEdit::ToleranceValue { source, value } = edit;
        let edit = catallax_import::PmiEdit::ToleranceValue { source: source.clone(), value: exact(value)? };
        bytes = catallax_import::patch_step_pmi(&bytes, Some(&edit)).map_err(refused)?;
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot_item() -> PmiItem<u32> {
        PmiItem {
            id: "Slot".to_owned(),
            kind: PmiKind::Slot {
                flats: [vec![1], vec![2]],
                ends: [vec![3], vec![4]],
                tolerance: Tolerance::Deviation { upper: 0.1, lower: 0.0 },
            },
        }
    }

    #[test]
    fn a_slot_is_three_dimensions_in_a_file_and_one_item_again_when_read() {
        let pmi = Pmi { items: vec![slot_item()], part: PartNotes::default() };
        let (held, counts) = to_catallax(&pmi, None).unwrap();
        assert_eq!(counts, [3]);
        let names: Vec<&str> = held.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(names, ["Slot/length", "Slot/width", "Slot/end radius"]);
        let (read, lost) = from_catallax(&held);
        assert!(lost.is_empty());
        assert_eq!(read, pmi);
    }

    #[test]
    fn dimensions_that_only_share_a_name_stay_apart() {
        let pmi = Pmi { items: vec![slot_item()], part: PartNotes::default() };
        let (mut held, _) = to_catallax(&pmi, None).unwrap();
        // A width under another tolerance is not this slot's.
        if let cx::ItemKind::Location(width) = &mut held.items[1].kind {
            width.limits = None;
        }
        let (read, _) = from_catallax(&held);
        assert_eq!(read.items.len(), 3);
    }

    fn text(value: &str) -> Decimal {
        Decimal::parse(value).unwrap()
    }

    fn segment(value: &str, material: MaterialCondition, letters: &[&str]) -> PositionSegment {
        PositionSegment {
            value_mm: text(value),
            diameter_zone: true,
            material,
            datums: letters.iter().map(|letter| DatumRef::new(letter)).collect(),
        }
    }

    fn named(kinds: Vec<PmiKind<u32>>, part: PartNotes) -> Pmi<u32> {
        let items = kinds.into_iter().enumerate().map(|(i, kind)| PmiItem { id: format!("Item {i}"), kind }).collect();
        Pmi { items, part }
    }

    #[test]
    fn the_newer_kinds_are_one_file_item_each_and_read_back_the_same() {
        let kinds = vec![
            PmiKind::Width { flats: [vec![1], vec![2]], tolerance: Tolerance::Symmetric { value: 0.1 } },
            PmiKind::Chamfer { bevel: vec![3], sides: [vec![1], vec![4]] },
            PmiKind::EdgeBreak { bevel: vec![3], sides: [vec![1], vec![4]], min_mm: text("0.5"), max_mm: text("4.5") },
            PmiKind::BasicAngle { planes: [vec![1], vec![3]] },
            PmiKind::DatumTarget(DatumTarget {
                datum: "A".into(),
                number: 2,
                face: 1,
                point_mm: [60.0, 8.0, 10.0],
                kind: TargetKind::Area {
                    area: TargetArea::Rectangular {
                        length_mm: text("4"),
                        width_mm: text("2"),
                        direction: [1.0, 0.0, 0.0],
                    },
                },
            }),
            PmiKind::PositionControl(PositionControl {
                features: vec![vec![5], vec![6]],
                frame: PositionFrame::Composite {
                    upper: segment("0.1", MaterialCondition::Maximum, &["A", "B", "C"]),
                    lower: segment("0.04", MaterialCondition::Least, &["A", "B"]),
                },
            }),
            PmiKind::PositionControl(PositionControl {
                features: vec![vec![6]],
                frame: PositionFrame::Single {
                    segment: segment("0.15", MaterialCondition::Regardless, &["A"]),
                    projected_zone: Some(ProjectedZone {
                        height_mm: text("8"),
                        direction: [0.0, 0.0, 1.0],
                        entry_faces: vec![1],
                    }),
                },
            }),
            PmiKind::Knurl { designation: "RGE 0.8 DIN 82".into(), face: 5 },
            PmiKind::FaceNote { text: "Mask this face".into(), face: 7 },
        ];
        let notes = PartNotes { standard: Some(DimensioningStandard::AsmeY14_5_2018), ..PartNotes::default() };
        let pmi = named(kinds, notes);
        let (held, counts) = to_catallax(&pmi, None).unwrap();
        assert_eq!(counts, [1; 9]);
        assert_eq!(held.part.standard, Some(cx::DimensioningStandard::AsmeY14_5_2018));
        // The chamfer's reference side stays first, and the composite stays one item.
        assert!(matches!(&held.items[1].kind, cx::ItemKind::Chamfer { sides: [first, _], .. } if first == &vec![1]));
        assert!(matches!(
            &held.items[5].kind,
            cx::ItemKind::Position(cx::PositionControl { frame: cx::PositionFrame::Composite { .. }, .. })
        ));
        let (read, lost) = from_catallax(&held);
        assert!(lost.is_empty(), "{lost:?}");
        assert_eq!(read, pmi);
    }

    #[test]
    fn a_plain_single_position_is_a_position_tolerance_in_a_file() {
        let control = PositionControl {
            features: vec![vec![5]],
            frame: PositionFrame::Single {
                segment: segment("0.2", MaterialCondition::Maximum, &["A", "B"]),
                projected_zone: None,
            },
        };
        let (held, _) =
            to_catallax(&named(vec![PmiKind::PositionControl(control)], PartNotes::default()), None).unwrap();
        let cx::ItemKind::Tolerance(tolerance) = &held.items[0].kind else { panic!("a position tolerance") };
        assert_eq!(tolerance.characteristic, cx::Characteristic::Position);
        assert_eq!((tolerance.diameter_zone, tolerance.material), (true, Some(cx::MaterialCondition::Maximum)));
        assert_eq!(tolerance.datums, ["A", "B"]);
        // A datum at a material boundary keeps the frame a position control.
        let mut bounded = segment("0.2", MaterialCondition::Regardless, &["A", "B"]);
        bounded.datums[1].material = MaterialCondition::Maximum;
        let control = PositionControl {
            features: vec![vec![5]],
            frame: PositionFrame::Single { segment: bounded, projected_zone: None },
        };
        let pmi = named(vec![PmiKind::PositionControl(control)], PartNotes::default());
        let (held, _) = to_catallax(&pmi, None).unwrap();
        assert!(matches!(&held.items[0].kind, cx::ItemKind::Position(_)));
        assert_eq!(from_catallax(&held).0, pmi);
    }

    #[test]
    fn a_hole_states_what_the_part_measured_and_keeps_its_depths_when_read() {
        let hole = |drill_depth: Option<Decimal>| PmiKind::Hole {
            pilot: vec![1],
            head: Some(HoleHead { kind: HoleHeadKind::Counterbore, faces: vec![2] }),
            tolerance: Tolerance::Deviation { upper: 0.1, lower: 0.0 },
            through: false,
            drill_depth,
            thread: Some(HoleThread { designation: "M5x0.8-6H".into(), depth: Some(text("4.5")) }),
        };
        let pmi = named(vec![hole(None)], PartNotes::default());
        // A measurement of nominals asks only for the pilot diameter.
        let (plain, _) = to_catallax(&pmi, None).unwrap();
        assert!(matches!(&plain.items[0].kind, cx::ItemKind::Size(cx::Size { kind: cx::SizeKind::Diameter, .. })));
        // A file states the head and the depth, so a hole nobody measured is refused.
        assert!(to_catallax(&pmi, Some(&BTreeMap::new())).is_err());
        let measured = HoleNominals {
            pilot_diameter_mm: 4.0,
            head: Some(HoleHeadNominals::Counterbore { diameter_mm: 10.0, depth_mm: 3.0 }),
            drill_depth_mm: Some(7.0),
        };
        let holes = BTreeMap::from([("Item 0".to_owned(), measured)]);
        let (held, counts) = to_catallax(&pmi, Some(&holes)).unwrap();
        assert_eq!(counts, [1]);
        let cx::ItemKind::Size(size) = &held.items[0].kind else { panic!("a size") };
        let cx::SizeKind::Hole(stated) = &size.kind else { panic!("a hole") };
        assert_eq!(size.features, [vec![1], vec![2]]);
        assert_eq!(size.thread.as_deref(), Some("M5x0.8-6H"));
        assert_eq!(
            stated.head,
            Some(cx::HoleHead::Counterbore { diameter: Rational::from_i64(10), depth: Rational::from_i64(3) })
        );
        assert_eq!(stated.drill_depth, Some(Rational::from_i64(7)));
        assert_eq!(stated.thread_depth, Some(Rational::parse("4.5").unwrap()));
        // Read again, the depth the file states is the hole's stated depth.
        let (read, lost) = from_catallax(&held);
        assert!(lost.is_empty(), "{lost:?}");
        assert_eq!(read.items[0].kind, hole(Some(text("7"))));
    }
}
