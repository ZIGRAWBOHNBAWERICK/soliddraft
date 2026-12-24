//! Assembly cuts and hole series: material removed from the parts of an assembly without
//! writing their files.
//!
//! An [`AssemblyCut`] starts at a point on a flat face of one part ([`CutStart`]) and goes
//! square into it. A plain cut removes a circle or a rectangle from every part it names. A
//! hole series drills each part by its role: clearance (ISO 273) in every part but the
//! last one the line enters, and tapped (ISO metric, 6H) or clearance in that one. The
//! start is stored in its part's own frame and every other part is found by the line, so
//! the cut follows the parts when they move.
//!
//! The shape is derived ([`shape`]): a part occurrence that a cut reaches shows a definition
//! of its own, its part rebuilt with the cut's features added in memory. Everything that
//! reads a definition (the view, mass, the bill of materials, interference, drawings, STEP
//! and robot export) therefore shows the cut part. A series whose holes were written into
//! the part files ([`parts`]) derives nothing; it remembers what it wrote.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use soliddraft_document::{ConfigurationId, DocumentId};
use soliddraft_model::hole_wizard::{HoleFit, HoleStandard, HoleType, fastener_tables};
use soliddraft_model::thread::is_internal_class;
use soliddraft_model::{FaceRef, FeatureId};

use crate::document::{AssemblyDocument, EditError};
use crate::path::OccurrencePath;
use crate::schema::{Assembly, Invalid};

mod entry;
pub mod parts;
pub mod shape;

/// The thread class a tapped hole has unless the user picks another.
pub const DEFAULT_CLASS: &str = "6H";

/// A cut or a hole series made in the assembly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssemblyCut {
    /// The id, from the assembly's counter.
    pub id: u32,
    /// The name the tree shows, such as "Hole series 1".
    pub name: String,
    /// Where it starts and which way it goes.
    pub start: CutStart,
    /// What it removes.
    pub kind: CutKind,
    /// The parts it cuts, by occurrence.
    pub parts: Vec<OccurrencePath>,
    /// Left out in the active configuration.
    #[serde(default, skip_serializing_if = "is_false")]
    pub suppressed: bool,
    /// Set when the holes were written into the part files: what each part received. The
    /// assembly then adds nothing of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written: Option<Vec<WrittenPart>>,
}

impl AssemblyCut {
    /// True for a hole series.
    pub fn is_holes(&self) -> bool {
        matches!(self.kind, CutKind::HoleSeries { .. })
    }
}

/// Where a cut starts, in the frame of one part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CutStart {
    /// The part whose face it starts on.
    pub path: OccurrencePath,
    /// The point, in the part's frame, in millimetres.
    pub point: [f64; 3],
    /// The unit normal of the face there, out of the part's material. The cut goes against
    /// it.
    pub normal: [f64; 3],
    /// A unit vector square to `normal`: the width of a rectangle.
    pub x_dir: [f64; 3],
    /// The face it is on, by the part's name for it: the start stays on it when the part
    /// changes. Adding a cut fills it in from the point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<FaceRef>,
}

/// What a cut removes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum CutKind {
    /// One hole through each part, sized for a metric screw.
    HoleSeries {
        /// The screw, such as `M6`.
        size: String,
        /// The ISO 273 clearance class: close (fine), normal (medium) or loose (coarse).
        #[serde(default)]
        fit: HoleFit,
        /// What the last part gets.
        #[serde(default)]
        last: LastHole,
        /// The tolerance class of the tapped hole; `6H` when unset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class: Option<String>,
        /// How deep the hole in the last part goes; through it when unset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        depth: Option<f64>,
    },
    /// A circle or a rectangle removed from every part.
    Cut {
        /// Its outline, centred on the start point.
        profile: CutProfile,
        /// How far from the start face it goes; through everything when unset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        depth: Option<f64>,
    },
}

/// What the last part of a hole series gets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LastHole {
    /// A tapped hole.
    #[default]
    Tapped,
    /// A clearance hole, for a nut behind it.
    Clearance,
}

/// The outline of a plain cut.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case", deny_unknown_fields)]
pub enum CutProfile {
    /// A round cut.
    Circle {
        /// Its diameter.
        diameter: f64,
    },
    /// A rectangular cut.
    Rectangle {
        /// Its size along the start's `x_dir`.
        width: f64,
        /// Its size across it.
        height: f64,
    },
}

/// What a hole series wrote into one part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WrittenPart {
    /// The occurrence.
    pub path: OccurrencePath,
    /// The part file's document.
    pub document: DocumentId,
    /// The part configuration that holds the hole; `None` for the one the file is saved in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<ConfigurationId>,
    /// The hole's feature in that part.
    pub feature: FeatureId,
    /// A mark of the hole as written, which tells when the parts have moved since.
    pub made: String,
}

/// A cut to add or to put in another's place.
#[derive(Clone, Debug, PartialEq)]
pub struct NewCut {
    /// The tree's name; numbered from the kind when unset.
    pub name: Option<String>,
    /// Where it starts.
    pub start: CutStart,
    /// What it removes.
    pub kind: CutKind,
    /// The parts it cuts.
    pub parts: Vec<OccurrencePath>,
}

/// Which configurations a new cut is in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CutScope {
    /// The active one. Every other configuration leaves it out.
    #[default]
    ThisConfiguration,
    /// All of them.
    AllConfigurations,
}

impl Assembly {
    /// The cut with this id.
    pub fn cut(&self, id: u32) -> Option<&AssemblyCut> {
        self.cuts.iter().find(|c| c.id == id)
    }

    fn cut_mut(&mut self, id: u32) -> Result<&mut AssemblyCut, EditError> {
        self.cuts.iter_mut().find(|c| c.id == id).ok_or_else(|| no_cut(id))
    }

    /// The ids of the cuts the truth leaves out.
    pub(crate) fn cuts_off(&self) -> Vec<u32> {
        self.cuts.iter().filter(|c| c.suppressed).map(|c| c.id).collect()
    }

    /// Checks every cut. A part it names that is gone is not an error: the cut leaves it
    /// out until it is back.
    pub(crate) fn validate_cuts(&self) -> Result<(), Invalid> {
        if !self.cuts.is_sorted_by_key(|c| c.id) {
            return Err(Invalid("cuts are not in id order".into()));
        }
        for cut in &self.cuts {
            check(cut).map_err(|m| Invalid(format!("{}: {m}", cut.name)))?;
        }
        Ok(())
    }
}

fn no_cut(id: u32) -> EditError {
    EditError::Invalid(format!("the assembly has no cut {id}"))
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// The metric screws a hole series can be made for.
pub fn hole_sizes() -> Vec<&'static str> {
    let clearance = fastener_tables(HoleStandard::Iso, HoleType::Simple)[0].sizes;
    let tapped = fastener_tables(HoleStandard::Iso, HoleType::StraightTap)[0].sizes;
    clearance.iter().map(|r| r.name).filter(|name| tapped.iter().any(|t| t.name == *name)).collect()
}

fn positive(value: f64, what: &str) -> Result<(), String> {
    if value.is_finite() && value > 0.0 && value < 1e6 {
        Ok(())
    } else {
        Err(format!("{what} must be more than zero millimetres"))
    }
}

fn check(cut: &AssemblyCut) -> Result<(), String> {
    // A cut's id is part of the ids of the faces it makes.
    if cut.id >= shape::CUT_IDS {
        return Err("the assembly has used too many ids for another cut".into());
    }
    if cut.name.trim().is_empty() {
        return Err("a cut needs a name".into());
    }
    if cut.parts.is_empty() {
        return Err("choose at least one part to cut".into());
    }
    let mut seen = HashSet::new();
    if let Some(p) = cut.parts.iter().find(|p| p.is_root() || !seen.insert(*p)) {
        return Err(format!("part {p} is listed twice"));
    }
    let s = &cut.start;
    let [n, x] = [s.normal, s.x_dir].map(glam::DVec3::from_array);
    let unit = |v: glam::DVec3| v.is_finite() && (v.length() - 1.0).abs() < 1e-9;
    if !s.point.iter().all(|v| v.is_finite()) || !unit(n) || !unit(x) || n.dot(x).abs() > 1e-9 {
        return Err("the start is not a point on a flat face".into());
    }
    match &cut.kind {
        CutKind::HoleSeries { size, class, depth, .. } => {
            if !hole_sizes().contains(&size.as_str()) {
                return Err(format!("there is no {size} screw; sizes run from M1.6 to M36"));
            }
            if let Some(class) = class.as_deref().filter(|c| !is_internal_class(c)) {
                return Err(format!("{class} is not a thread class such as 6H"));
            }
            if let Some(d) = depth {
                positive(*d, "the hole depth")?;
            }
        }
        CutKind::Cut { profile, depth } => {
            match *profile {
                CutProfile::Circle { diameter } => positive(diameter, "the diameter")?,
                CutProfile::Rectangle { width, height } => {
                    positive(width, "the width")?;
                    positive(height, "the height")?;
                }
            }
            if let Some(d) = depth {
                positive(*d, "the depth")?;
            }
            if cut.written.is_some() {
                return Err("only a hole series is written into the parts".into());
            }
        }
    }
    Ok(())
}

impl AssemblyDocument {
    /// Changes the cuts as one undo step. The parts show other faces afterwards, so the
    /// change goes the way a component's change of configuration does: the mates find
    /// their faces again, and one whose face is gone is marked to fix.
    pub(crate) fn change_cuts<T>(
        &mut self,
        label: &str,
        change: impl FnOnce(&mut Assembly) -> Result<T, EditError>,
    ) -> Result<T, EditError> {
        self.cancel_drag();
        self.finish_loading();
        let mut truth = self.assembly.clone();
        let out = change(&mut truth)?;
        truth.validate_cuts().map_err(|e| EditError::Invalid(e.0))?;
        self.reshow(label, truth)?;
        Ok(out)
    }

    /// Adds a cut and returns its id. One undo step.
    pub fn add_cut(&mut self, mut cut: NewCut, scope: CutScope) -> Result<u32, EditError> {
        self.finish_loading();
        self.name_start_face(&mut cut.start)?;
        let label = match cut.kind {
            CutKind::HoleSeries { .. } => "Hole series",
            CutKind::Cut { .. } => "Cut",
        };
        self.change_cuts(label, |truth| {
            let number = 1 + truth.cuts.iter().filter(|c| c.name.starts_with(label)).count();
            let name = cut.name.unwrap_or_else(|| format!("{label} {number}"));
            let id = truth.take_id();
            truth.cuts.push(AssemblyCut {
                id,
                name,
                start: cut.start,
                kind: cut.kind,
                parts: cut.parts,
                suppressed: false,
                written: None,
            });
            if scope == CutScope::ThisConfiguration {
                for state in truth.configurations.iter_mut().filter_map(|c| c.state.as_mut()) {
                    state.cuts_off.push(id);
                }
            }
            Ok(id)
        })
    }

    /// Gives cut `id` another name, start, size or list of parts. One undo step. Holes
    /// already written into part files stay as they are until they are written again.
    pub fn edit_cut(&mut self, id: u32, mut new: NewCut) -> Result<(), EditError> {
        self.finish_loading();
        self.name_start_face(&mut new.start)?;
        self.change_cuts("Edit cut", |truth| {
            let cut = truth.cut_mut(id)?;
            if let Some(name) = new.name {
                cut.name = name;
            }
            cut.start = new.start;
            cut.kind = new.kind;
            cut.parts = new.parts;
            if !cut.is_holes() {
                cut.written = None;
            }
            Ok(())
        })
    }

    /// Removes a cut. One undo step. Holes it wrote into part files stay there.
    pub fn delete_cut(&mut self, id: u32) -> Result<(), EditError> {
        self.change_cuts("Delete cut", |truth| {
            truth.cut_mut(id)?;
            truth.cuts.retain(|c| c.id != id);
            for state in truth.configurations.iter_mut().filter_map(|c| c.state.as_mut()) {
                state.cuts_off.retain(|c| *c != id);
            }
            Ok(())
        })
    }

    /// Leaves a cut out of the active configuration, or puts it back. One undo step.
    pub fn set_cut_suppressed(&mut self, id: u32, suppressed: bool) -> Result<(), EditError> {
        let label = if suppressed { "Suppress cut" } else { "Unsuppress cut" };
        self.change_cuts(label, |truth| {
            truth.cut_mut(id)?.suppressed = suppressed;
            Ok(())
        })
    }
}
