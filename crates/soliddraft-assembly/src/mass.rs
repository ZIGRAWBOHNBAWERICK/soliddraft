//! Mass properties of the whole assembly: each part's exact volume, centre of mass and
//! inertia, weighed at its material's density and moved to where the assembly places it,
//! through every level of sub-assembly and pattern.
//!
//! - Hidden parts count; suppressed parts do not.
//! - The frame is the open assembly's. Inertia is about the centre of mass, along the
//!   assembly's axes.
//! - Parts that overlap are counted as they are: the shared volume counts once for each.
//! - A part's surface bodies enclose no volume and add nothing; its solids count.
//! - A part that cannot be measured, such as a mesh reference, is left out and named, and
//!   so is a sub-assembly that could not be read.
//! - A part with no density has an unknown mass, so the assembly's mass, centre of mass
//!   and inertia are unknown too; its volume still counts.

use std::collections::HashMap;

use serde::Serialize;
use serde::ser::{SerializeMap, Serializer};
use soliddraft_document::DocKind;
use soliddraft_kernel_api::{Amount, BodyAccuracy, BodyId, BodyKind, Kernel, MassProperties};
use soliddraft_materials::mass::{self, Mass, Placed, Unknown};
use soliddraft_model::{Document as PartDocument, FeatureStatus};

use crate::configure::PlacedOccurrence;
use crate::document::AssemblyDocument;
use crate::occurrence::Flags;
use crate::path::OccurrencePath;
use crate::placement::Placement;
use crate::source::KernelSource;
use crate::store::DefinitionIndex;

/// How one body is measured: the kernel's mass properties under the caller's work limit.
pub type Measure<'a> = dyn Fn(&dyn Kernel, BodyId) -> Result<MassProperties, String> + 'a;

/// A part occurrence the report says something about.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NamedPart {
    /// Which occurrence.
    pub path: OccurrencePath,
    /// Its name in the tree.
    pub name: String,
    /// What the report says of it.
    pub why: String,
}

/// One part occurrence weighed where the assembly places it.
#[derive(Clone, Debug, PartialEq)]
pub struct PartMass {
    /// Which occurrence.
    pub path: OccurrencePath,
    /// Its name in the tree.
    pub name: String,
    /// Its volume, mm³; zero when it could not be measured. An estimate when its shape is
    /// approximate.
    pub volume_mm3: Amount,
    /// Mass, centre of mass and inertia in the assembly's frame, or why they are unknown.
    pub mass: Result<Mass, String>,
    /// Whether it could be measured at all.
    pub measured: bool,
}

/// The mass properties of an assembly.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct MassReport {
    /// The volume of the parts counted, mm³, and whether it holds an estimated part.
    #[serde(flatten, serialize_with = "volume_fields")]
    pub volume_mm3: Amount,
    /// Mass, centre of mass and inertia in the assembly's frame; unset while a part's
    /// mass is unknown or nothing was measured.
    pub mass: Option<Mass>,
    /// How many part occurrences were counted.
    pub parts: usize,
    /// The occurrences left out of every number, and why.
    pub left_out: Vec<NamedPart>,
    /// The occurrences whose mass is unknown, and why.
    pub unknown_mass: Vec<NamedPart>,
    /// The occurrences whose inertia is unavailable, which leaves the assembly's unset.
    pub no_inertia: Vec<NamedPart>,
    /// The occurrences whose numbers are estimates.
    pub approximate: Vec<NamedPart>,
}

/// A volume as the report's `volume_mm3`, with its `estimate` beside it when it is one.
fn volume_fields<S: Serializer>(volume: &Amount, serializer: S) -> Result<S::Ok, S::Error> {
    let mut out = serializer.serialize_map(None)?;
    out.serialize_entry("volume_mm3", &volume.without_mark())?;
    if let Some(estimate) = volume.estimate() {
        out.serialize_entry("estimate", &estimate)?;
    }
    out.end()
}

/// One part's numbers in its own frame.
struct Measured {
    volume: Amount,
    mass: Result<Mass, Unknown>,
}

impl AssemblyDocument {
    /// The assembly's mass properties, each part rebuilt on `source`'s kernel at the
    /// revision the assembly pins and measured by `measure`.
    pub fn mass_report(&mut self, source: &KernelSource, measure: &Measure<'_>) -> MassReport {
        let parts = self.part_masses(source, measure);
        let mut report = MassReport::default();
        let mut placed = Vec::new();
        for occurrence in self.unread_sub_assemblies() {
            report.left_out.push(NamedPart {
                path: occurrence.path,
                name: occurrence.label,
                why: "the sub-assembly could not be read, so its parts are not counted".into(),
            });
        }
        for part in parts {
            let named = |why: String| NamedPart { path: part.path.clone(), name: part.name.clone(), why };
            if !part.measured {
                report.left_out.push(named(part.mass.err().unwrap_or_default()));
                continue;
            }
            report.parts += 1;
            report.volume_mm3 = report.volume_mm3 + part.volume_mm3;
            if let Some(estimate) = part.volume_mm3.estimate() {
                // "estimate, within about 0.2%" reads on from "estimates".
                let words = estimate.words();
                let within = words.trim_start_matches("estimate");
                report
                    .approximate
                    .push(named(format!("its shape is approximate, so its numbers are estimates{within}")));
            }
            match &part.mass {
                Ok(mass) => {
                    if mass.inertia_kg_mm2.is_none() {
                        report.no_inertia.push(named("its inertia is unavailable".into()));
                    }
                    placed.push(*mass);
                }
                Err(why) => report.unknown_mass.push(named(why.clone())),
            }
        }
        if report.unknown_mass.is_empty() && !placed.is_empty() {
            report.mass = Some(mass::combine_in_place(placed));
        }
        report
    }

    /// Every active part occurrence weighed where the assembly places it, as
    /// [`Self::mass_report`] sums them.
    pub fn part_masses(&mut self, source: &KernelSource, measure: &Measure<'_>) -> Vec<PartMass> {
        self.finish_loading();
        let mut measured: HashMap<DefinitionIndex, Result<Measured, String>> = HashMap::new();
        let leaves: Vec<PlacedOccurrence> =
            self.placed_occurrences().into_iter().filter(PlacedOccurrence::is_active_leaf).collect();
        leaves
            .into_iter()
            .map(|occurrence| {
                let out = |mass, volume_mm3, measured| PartMass {
                    path: occurrence.path.clone(),
                    name: occurrence.label.clone(),
                    volume_mm3,
                    mass,
                    measured,
                };
                if occurrence.kind != DocKind::Part {
                    return out(Err("a mesh reference with no exact solid".into()), Amount::default(), false);
                }
                let part = measured.entry(occurrence.definition).or_insert_with(|| {
                    let part = self.exact(occurrence.definition, source)?;
                    let part = part.lock().map_err(|_| "the part is unavailable".to_owned())?;
                    measure_part(&part, measure)
                });
                match part {
                    Ok(part) => {
                        let mass = match &part.mass {
                            Ok(mass) => {
                                mass::combine([Ok(place(*mass, occurrence.placement))]).map_err(|why| why.to_string())
                            }
                            Err(why) => Err(why.to_string()),
                        };
                        out(mass, part.volume, true)
                    }
                    Err(why) => out(Err(why.clone()), Amount::default(), false),
                }
            })
            .collect()
    }

    /// The unsuppressed sub-assemblies whose contents could not be read, so the tree has
    /// nothing under them.
    pub(crate) fn unread_sub_assemblies(&self) -> Vec<PlacedOccurrence> {
        let unread = |o: &PlacedOccurrence| {
            o.flags.has(Flags::ASSEMBLY)
                && !o.flags.has(Flags::SUPPRESSED)
                && self.store().get(o.definition).assembly.is_none()
        };
        self.placed_occurrences().into_iter().filter(unread).collect()
    }
}

fn place(mass: Mass, at: Placement) -> Placed {
    let m = at.matrix();
    Placed {
        mass,
        rotation: [m.row(0).to_array(), m.row(1).to_array(), m.row(2).to_array()],
        translation_mm: at.translation.to_array(),
    }
}

/// A part's volume and mass in its own frame, every solid body at its own material.
fn measure_part(part: &PartDocument, measure: &Measure<'_>) -> Result<Measured, String> {
    let broken = |s: &FeatureStatus| {
        matches!(s, FeatureStatus::Failed(_) | FeatureStatus::RepairNeeded(_) | FeatureStatus::Blocked(_))
    };
    if part.statuses().iter().any(|(_, status)| broken(status)) {
        return Err("some of its features did not build".into());
    }
    let kernel = part.kernel();
    let mut volume = Amount::default();
    let mut masses = Vec::new();
    let mut unknown = None;
    for (key, body) in part.live_bodies() {
        if kernel.body_kind(body).is_ok_and(|kind| kind == BodyKind::Sheet) {
            continue;
        }
        let mut properties = measure(kernel.as_ref(), body)?;
        if properties.volume <= 0.0 {
            return Err("its body encloses no volume".into());
        }
        let approximate = kernel.body_accuracy(body).is_ok_and(|a| a != BodyAccuracy::Exact);
        properties.volume = properties.volume.doubted(approximate);
        volume = volume + properties.volume;
        match mass::of_body(&properties, part.body_material(key, part.active_configuration())) {
            Ok(mass) => masses.push(mass),
            Err(why) => unknown = Some(why),
        }
    }
    if volume == 0.0 {
        return Err("it has no solid body".into());
    }
    let mass = match unknown {
        Some(why) => Err(why),
        None => Ok(mass::combine_in_place(masses)),
    };
    Ok(Measured { volume, mass })
}
