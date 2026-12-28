//! Sheet metal: a base flange, edge flanges folded from its edges, and the flat pattern.
//!
//! A part has one base flange, and that flange holds the part's sheet settings: the
//! thickness, the inside bend radius, and either a K factor or a bend table. The formed
//! solid is made of flat pieces and round bend pieces, so holes, cuts and fillets work
//! on it as on any other solid.
//!
//! Beside the solid a flange records its [`Sheet`]: the flat panels, the bends that join
//! them and which faces belong to each. [`Document::flat_pattern`](crate::Document::flat_pattern)
//! unrolls the faces the finished body has now, so holes, cuts and rounded corners made
//! after the flanges are in the pattern too.

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::{Origin, Vec3, as_meant};
use soliddraft_sketch::P2;

use crate::feature::FeatureId;
use crate::reference::EdgeRef;

mod build;
mod flat;

pub use flat::{BendLine, FlatCurve, FlatNames, FlatPattern};

/// The K factor a new part starts with.
pub const DEFAULT_K_FACTOR: f64 = 0.44;

/// Sizes closer than this count as the same size, in mm or degrees.
const SAME: f64 = 1e-6;

/// The longest length a flange takes, mm.
const MAX_LENGTH: f64 = 100_000.0;

fn default_k_factor() -> f64 {
    DEFAULT_K_FACTOR
}

fn right_angle() -> f64 {
    90.0
}

fn is_right_angle(angle: &f64) -> bool {
    *angle == 90.0
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0 && value <= MAX_LENGTH
}

/// A length as a message shows it: at most three decimals, no trailing zeros.
pub(crate) fn mm(value: f64) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0".into() } else { text.into() }
}

/// What the numbers in a bend table are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BendMeasure {
    /// How much shorter the flat sheet is than the two outside lengths added together.
    #[default]
    Deduction,
    /// The length of flat sheet the bend itself takes up.
    Allowance,
}

/// One measured bend: the sheet and tooling it was made with, and its number.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BendRow {
    /// Sheet thickness, mm.
    pub thickness: f64,
    /// Inside radius, mm.
    pub radius: f64,
    /// How far the sheet is bent, in degrees: 90 for a square corner.
    pub angle_deg: f64,
    /// The deduction or allowance, mm.
    pub value: f64,
}

/// Measured bends from a press brake. While a part has one it replaces the K factor.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BendTable {
    /// What the rows' numbers are.
    #[serde(default)]
    pub measure: BendMeasure,
    /// The measured bends. A bend uses the row with its thickness, radius and angle.
    pub rows: Vec<BendRow>,
}

impl BendTable {
    /// Whether the table has a row for this bend, whatever number it holds.
    pub fn has_row(&self, thickness: f64, radius: f64, angle_deg: f64) -> bool {
        let bend = BendRow { thickness, radius, angle_deg, value: 0.0 };
        self.rows.iter().any(|row| same_bend(row, &bend))
    }

    /// The same measured bends as `measure`: each row's allowance from its deduction or
    /// the other way round, the two adding up to twice the outside setback. A table holds
    /// no number below zero, so a row that would need one refuses the change.
    pub fn in_measure(&self, measure: BendMeasure) -> Result<BendTable, String> {
        if measure == self.measure {
            return Ok(self.clone());
        }
        let (new, old) = match measure {
            BendMeasure::Deduction => ("deduction", "allowances"),
            BendMeasure::Allowance => ("allowance", "deductions"),
        };
        let convert = |row: &BendRow| {
            let value = tidy(2.0 * outside_setback(row.angle_deg, row.radius, row.thickness) - row.value);
            if value < 0.0 {
                return Err(format!(
                    "The {}° bend's {new} would be below zero, so the table keeps its {old}.",
                    mm(row.angle_deg)
                ));
            }
            Ok(BendRow { value, ..*row })
        };
        Ok(BendTable { measure, rows: self.rows.iter().map(convert).collect::<Result<_, _>>()? })
    }
}

/// The sheet a part is made from. Every flange of the part uses the same settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SheetSettings {
    /// Sheet thickness, mm.
    pub thickness: f64,
    /// Inside bend radius, mm. An edge flange may give its own.
    pub radius: f64,
    /// How far the neutral line lies from the inside of a bend, as a part of the
    /// thickness.
    #[serde(default = "default_k_factor")]
    pub k_factor: f64,
    /// A bend table, which replaces the K factor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<BendTable>,
}

impl SheetSettings {
    /// Settings with the starting K factor and no bend table.
    pub fn new(thickness: f64, radius: f64) -> Self {
        SheetSettings { thickness, radius, k_factor: DEFAULT_K_FACTOR, table: None }
    }

    /// Why the settings cannot be used, for people, or `None`.
    pub fn problem(&self) -> Option<String> {
        if !positive(self.thickness) {
            return Some("Give the sheet a thickness above zero.".into());
        }
        if !positive(self.radius) {
            return Some("Give the bends an inside radius above zero.".into());
        }
        if !(self.k_factor.is_finite() && (0.0..=1.0).contains(&self.k_factor)) {
            return Some("The K factor must be between 0 and 1.".into());
        }
        let table = self.table.as_ref()?;
        if table.rows.is_empty() {
            return Some("The bend table has no rows.".into());
        }
        let sound = |r: &BendRow| {
            positive(r.thickness)
                && positive(r.radius)
                && bend_angle(r.angle_deg)
                && r.value.is_finite()
                && r.value >= 0.0
        };
        if !table.rows.iter().all(sound) {
            return Some(
                "Each bend table row needs a thickness, a radius, an angle between 0 and 180 degrees and a number of 0 or more."
                    .into(),
            );
        }
        let twice = table.rows.iter().enumerate().any(|(i, a)| table.rows[..i].iter().any(|b| same_bend(a, b)));
        twice.then(|| "The bend table has two rows for the same thickness, radius and angle.".into())
    }

    /// The row a measured table would hold for this bend if it were made exactly as the
    /// K factor says: the deduction, or for a bend past square where the flat sheet is
    /// longer than the outside lengths, the allowance.
    fn k_factor_value(&self, measure: BendMeasure, angle_deg: f64, radius: f64) -> f64 {
        let allowance = angle_deg.to_radians() * (radius + self.k_factor * self.thickness);
        match measure {
            BendMeasure::Allowance => tidy(allowance),
            BendMeasure::Deduction => tidy(2.0 * outside_setback(angle_deg, radius, self.thickness) - allowance),
        }
    }

    /// A row for one bend of this sheet, holding what the K factor gives it. A bend past
    /// square where the flat sheet is longer than the outside lengths has no deduction,
    /// so it is refused in a table of deductions.
    pub fn table_row(&self, measure: BendMeasure, angle_deg: f64, radius: f64) -> Result<BendRow, String> {
        let value = self.k_factor_value(measure, angle_deg, radius);
        if value < 0.0 {
            return Err(format!(
                "A {}° bend's deduction would be below zero. Switch the table to Allowance to add it.",
                mm(angle_deg)
            ));
        }
        Ok(BendRow { thickness: self.thickness, radius, angle_deg, value })
    }

    /// A bend table that gives each of `bends`, an angle and an inside radius, the flat
    /// length the K factor gives it, so the part keeps its flat size when the table takes
    /// over. It holds deductions, or allowances when a bend's deduction would be below
    /// zero, which a table cannot hold.
    pub fn table_from_k_factor(&self, bends: &[(f64, f64)]) -> BendTable {
        let negative =
            bends.iter().any(|&(angle, radius)| self.k_factor_value(BendMeasure::Deduction, angle, radius) < 0.0);
        let measure = if negative { BendMeasure::Allowance } else { BendMeasure::Deduction };
        let row = |&(angle_deg, radius): &(f64, f64)| {
            let value = self.k_factor_value(measure, angle_deg, radius);
            BendRow { thickness: self.thickness, radius, angle_deg, value }
        };
        BendTable { measure, rows: bends.iter().map(row).collect() }
    }

    /// The length of flat sheet a bend takes up, mm.
    pub fn allowance(&self, angle_deg: f64, radius: f64) -> Result<f64, String> {
        let Some(table) = &self.table else {
            return Ok(angle_deg.to_radians() * (radius + self.k_factor * self.thickness));
        };
        let wanted = BendRow { thickness: self.thickness, radius, angle_deg, value: 0.0 };
        let Some(row) = table.rows.iter().find(|row| same_bend(row, &wanted)) else {
            return Err(format!(
                "The bend table has no row for {} mm thick, {} mm inside radius and {}°. Add that row, or remove the table to use the K factor.",
                mm(self.thickness),
                mm(radius),
                mm(angle_deg)
            ));
        };
        let allowance = match table.measure {
            BendMeasure::Allowance => row.value,
            BendMeasure::Deduction => 2.0 * outside_setback(angle_deg, radius, self.thickness) - row.value,
        };
        if allowance <= 0.0 {
            return Err(format!(
                "The bend table takes {} mm off a {}° bend, which is more than the bend's own length.",
                mm(row.value),
                mm(angle_deg)
            ));
        }
        Ok(allowance)
    }
}

fn same_bend(a: &BendRow, b: &BendRow) -> bool {
    [(a.thickness, b.thickness), (a.radius, b.radius), (a.angle_deg, b.angle_deg)]
        .iter()
        .all(|(x, y)| (x - y).abs() <= SAME)
}

/// Whether a sheet can be bent this far.
fn bend_angle(angle_deg: f64) -> bool {
    (0.1..=179.0).contains(&as_meant(angle_deg))
}

/// Tangent of half of `angle_deg`, exactly 1 for a right angle.
fn half_tangent(angle_deg: f64) -> f64 {
    if as_meant(angle_deg) == 90.0 { 1.0 } else { (angle_deg.to_radians() / 2.0).tan() }
}

/// Sine and cosine of `angle_deg`, exactly 1 and 0 for a right angle.
fn sin_cos(angle_deg: f64) -> (f64, f64) {
    if as_meant(angle_deg) == 90.0 { (1.0, 0.0) } else { angle_deg.to_radians().sin_cos() }
}

/// How far a bend starts behind the outside of the bent sheet: where the two outside
/// faces would meet, or for a bend past square the outermost point of the bend.
fn outside_setback(angle_deg: f64, radius: f64, thickness: f64) -> f64 {
    (radius + thickness) * half_tangent(angle_deg.min(90.0))
}

/// A coordinate to the billionth of a millimetre. Pieces that meet are placed with the
/// same short decimals, so they meet exactly.
fn tidy(value: f64) -> f64 {
    let value = (value * 1e9).round() / 1e9;
    if value == 0.0 { 0.0 } else { value }
}

fn tidy3(p: Vec3) -> Vec3 {
    Vec3::new(tidy(p.x), tidy(p.y), tidy(p.z))
}

/// The first piece of a sheet metal part, with the settings of the whole part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaseFlangeFeature {
    /// One closed outline, which makes a flat plate, or one open chain of lines, which
    /// makes a strip bent at each corner.
    pub sketch: FeatureId,
    /// The part's sheet settings.
    pub sheet: SheetSettings,
    /// How wide the strip of an open chain is, along the sketch's normal, mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    /// Puts the thickness on the other side of the sketch. A closed outline is thickened
    /// along the sketch's normal, and an open chain on the left of its first line.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip: bool,
}

impl BaseFlangeFeature {
    /// Why the flange cannot be made as it stands, for people, or `None`.
    pub fn problem(&self) -> Option<String> {
        self.sheet.problem().or_else(|| {
            self.width.is_some_and(|w| !positive(w)).then(|| "Give the base flange a width above zero.".into())
        })
    }
}

/// What an edge flange's length measures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlangeLength {
    /// To the outside of the bend, where the two outside faces would meet.
    #[default]
    Outside,
    /// Only the straight part after the bend.
    Flat,
}

/// A square notch beside a bend, so the sheet does not tear there.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Relief {
    /// Across the edge, mm.
    pub width: f64,
    /// In from the edge, mm.
    pub depth: f64,
}

/// A flange folded from a straight edge of the sheet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EdgeFlangeFeature {
    /// An outside edge of the sheet. The flange folds towards the face the edge is on.
    pub edge: Box<EdgeRef>,
    /// How long the flange is, mm.
    pub length: f64,
    /// What the length measures.
    #[serde(default)]
    pub length_from: FlangeLength,
    /// How far the sheet is bent, in degrees.
    #[serde(default = "right_angle", skip_serializing_if = "is_right_angle")]
    pub angle_deg: f64,
    /// The inside radius, when it is not the part's, mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f64>,
    /// Where the flange starts along the edge, mm. It is measured from the edge's left
    /// end, seen from the base flange's upper side with the flange pointing away.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub offset: f64,
    /// How wide the flange is; the rest of the edge when left out, mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    /// How far in from the edge the bend starts, mm. Left out, the outside of the bent
    /// sheet stays where the edge was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setback: Option<f64>,
    /// The notch at each end that has sheet beside it. Left out, it is one thickness
    /// wide and reaches one thickness past the start of the bend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relief: Option<Relief>,
    /// Folds the other way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip: bool,
}

/// The settings of an edge flange that decide what it takes for those left out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlangeSettings {
    /// How far the sheet is bent, in degrees.
    pub angle_deg: f64,
    /// The flange's own inside radius, mm.
    pub radius: Option<f64>,
    /// Where the flange starts along the edge, mm.
    pub offset: f64,
    /// Its own width, mm.
    pub width: Option<f64>,
    /// Its own setback, mm.
    pub setback: Option<f64>,
    /// Its own relief notch.
    pub relief: Option<Relief>,
}

/// What an edge flange is built with: each setting as given, or what it takes when the
/// setting is left out. Giving a setting the value here leaves the flange as it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlangeInUse {
    /// Inside radius, mm.
    pub radius: f64,
    /// How far in from the edge the bend starts, mm.
    pub setback: f64,
    /// How wide the flange is, mm; unknown without its edge, or with an offset past the
    /// edge's end.
    pub width: Option<f64>,
    /// The relief notch. None when the flange has no notch size: its bend starts on the
    /// edge and it stops short of an end of it, where a size would cut a new notch.
    pub relief: Option<Relief>,
}

impl FlangeSettings {
    /// The values in use on a sheet `thickness` thick with the inside radius
    /// `sheet_radius`, along an edge `edge_length` long when that is known.
    fn in_use(&self, thickness: f64, sheet_radius: f64, edge_length: Option<f64>) -> FlangeInUse {
        let radius = self.radius.unwrap_or(sheet_radius);
        let setback = self.setback.map_or_else(|| tidy(outside_setback(self.angle_deg, radius, thickness)), tidy);
        let width = self.width.or_else(|| edge_length.map(|l| tidy(l - self.offset)).filter(|w| *w > SAME));
        // A given width on an unknown edge may stop short of it.
        let short_of_an_end = self.offset > SAME
            || self.width.is_some_and(|width| edge_length.is_none_or(|l| l - (self.offset + width) > SAME));
        let relief =
            self.relief.or_else(|| (setback > SAME || !short_of_an_end).then(|| automatic_relief(setback, thickness)));
        FlangeInUse { radius, setback, width, relief }
    }
}

/// The relief notch of a flange that is given none: one thickness wide and one thickness
/// past where the bend starts.
fn automatic_relief(setback: f64, thickness: f64) -> Relief {
    Relief { width: thickness, depth: tidy(setback + thickness) }
}

impl EdgeFlangeFeature {
    /// The settings that decide the values left out.
    pub fn settings(&self) -> FlangeSettings {
        FlangeSettings {
            angle_deg: self.angle_deg,
            radius: self.radius,
            offset: self.offset,
            width: self.width,
            setback: self.setback,
            relief: self.relief,
        }
    }

    /// A square flange along the whole of `edge`, `length` long outside.
    pub fn new(edge: EdgeRef, length: f64) -> Self {
        EdgeFlangeFeature {
            edge: Box::new(edge),
            length,
            length_from: FlangeLength::Outside,
            angle_deg: 90.0,
            radius: None,
            offset: 0.0,
            width: None,
            setback: None,
            relief: None,
            flip: false,
        }
    }

    /// Why the flange cannot be made as it stands, for people, or `None`.
    pub fn problem(&self) -> Option<String> {
        let from_zero = |v: f64| v.is_finite() && (0.0..=MAX_LENGTH).contains(&v);
        if !positive(self.length) {
            Some("Give the flange a length above zero.".into())
        } else if !bend_angle(self.angle_deg) {
            Some("The bend angle must be between 0.1 and 179 degrees.".into())
        } else if self.radius.is_some_and(|r| !positive(r)) {
            Some("Give the bend an inside radius above zero.".into())
        } else if !from_zero(self.offset) || self.setback.is_some_and(|s| !from_zero(s)) {
            Some("The flange's offset and setback cannot be negative.".into())
        } else if self.width.is_some_and(|w| !positive(w)) {
            Some("Give the flange a width above zero.".into())
        } else if self.relief.is_some_and(|r| !positive(r.width) || !positive(r.depth)) {
            Some("Give the relief a width and a depth above zero.".into())
        } else {
            None
        }
    }
}

/// A face of a bend or of an edge flange.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SheetPart {
    /// The inside of a bend.
    BendInside,
    /// The outside of a bend.
    BendOutside,
    /// The flange's flat face on the inside of its bend.
    InsideFace,
    /// The flange's flat face on the outside of its bend.
    OutsideFace,
    /// The flange's far end.
    Tip,
    /// The flange's side at the left end of its edge.
    LeftSide,
    /// The flange's side at the right end of its edge.
    RightSide,
    /// A wall of a relief notch.
    Relief,
}

impl SheetPart {
    /// The part's name for people.
    pub fn label(self) -> &'static str {
        match self {
            SheetPart::BendInside => "Bend inside",
            SheetPart::BendOutside => "Bend outside",
            SheetPart::InsideFace => "Inside face",
            SheetPart::OutsideFace => "Outside face",
            SheetPart::Tip => "Tip",
            SheetPart::LeftSide => "Left side",
            SheetPart::RightSide => "Right side",
            SheetPart::Relief => "Relief",
        }
    }
}

/// A flat piece of the formed sheet. Its frame lies on the upper face, the one the base
/// flange's sketch is seen from, with the normal pointing out of the material.
#[derive(Clone, Debug)]
pub(crate) struct Panel {
    pub origin: Vec3,
    pub x: Vec3,
    pub y: Vec3,
    pub normal: Vec3,
    /// What made the upper face and the lower face.
    pub skins: [Origin; 2],
}

impl Panel {
    /// A point of the upper face in model space.
    pub fn point(&self, p: P2) -> Vec3 {
        self.origin + self.x * p.u + self.y * p.v
    }

    /// A model point's place on the panel, seen along the normal.
    pub fn local(&self, p: Vec3) -> P2 {
        let d = p - self.origin;
        P2::new(d.dot(self.x), d.dot(self.y))
    }

    /// A direction along the panel in model space.
    pub fn along(&self, d: P2) -> Vec3 {
        self.x * d.u + self.y * d.v
    }
}

/// A round piece between two panels.
#[derive(Clone, Debug)]
pub(crate) struct Bend {
    /// The panel it starts from and the one it leads to, by index.
    pub panels: [usize; 2],
    /// The left end of the line it starts on, in the first panel's frame.
    pub at: P2,
    /// Along that line, and away from the first panel.
    pub along: P2,
    pub out: P2,
    pub width: f64,
    pub angle_deg: f64,
    /// Inside radius.
    pub radius: f64,
    /// Whether it folds towards the upper face.
    pub up: bool,
    /// What made its face on the upper side and on the lower side.
    pub skins: [Origin; 2],
    /// The flange that made it.
    pub feature: FeatureId,
}

/// A unit direction, exactly along an axis when it is within rounding of one.
fn settled(d: Vec3) -> Vec3 {
    let settle = |v: f64| if (v - v.round()).abs() < 1e-12 { v.round() + 0.0 } else { v };
    Vec3::new(settle(d.x), settle(d.y), settle(d.z))
}

/// How a formed sheet is put together, as the last flange left it.
#[derive(Clone, Debug)]
pub(crate) struct Sheet {
    pub thickness: f64,
    /// The first panel is the base; a bend's second panel comes after its first.
    pub panels: Vec<Panel>,
    pub bends: Vec<Bend>,
}

impl Sheet {
    /// The sheet mirrored across the plane through `origin` square to `normal`, with each
    /// face it knows under the name `copied` gives. Every panel is still seen from its upper
    /// face, so left and right change places. `None` when a face has no copy.
    pub(crate) fn mirrored(
        &self,
        origin: Vec3,
        normal: Vec3,
        copied: &dyn Fn(&Origin) -> Option<Origin>,
    ) -> Option<Sheet> {
        let turn = |d: Vec3| d - normal * (2.0 * d.dot(normal));
        let skins = |[upper, lower]: &[Origin; 2]| Some([copied(upper)?, copied(lower)?]);
        // A panel's frame starts at one end of its bend, and in the mirror at the other.
        let mut widths = vec![0.0; self.panels.len()];
        for bend in &self.bends {
            widths[bend.panels[1]] = bend.width;
        }
        let mirror_panel = |(panel, width): (&Panel, &f64)| {
            Some(Panel {
                origin: tidy3(origin + turn(panel.point(P2::new(*width, 0.0)) - origin)),
                x: settled(turn(panel.x) * -1.0),
                y: settled(turn(panel.y)),
                normal: settled(turn(panel.normal)),
                skins: skins(&panel.skins)?,
            })
        };
        let mirror_bend = |bend: &Bend| {
            let end = bend.at + bend.along.scale(bend.width);
            Some(Bend {
                at: P2::new(tidy(widths[bend.panels[0]] - end.u), tidy(end.v)),
                along: P2::new(bend.along.u, 0.0 - bend.along.v),
                out: P2::new(0.0 - bend.out.u, bend.out.v),
                skins: skins(&bend.skins)?,
                ..bend.clone()
            })
        };
        Some(Sheet {
            thickness: self.thickness,
            panels: self.panels.iter().zip(&widths).map(mirror_panel).collect::<Option<_>>()?,
            bends: self.bends.iter().map(mirror_bend).collect::<Option<_>>()?,
        })
    }
}

/// The frame of the panel at the far end of a bend that starts at `at` on `from`'s upper
/// face. Its x axis runs along the bend and its y axis away from it.
fn beyond_bend(from: &Panel, bend: &Bend, thickness: f64, skins: [Origin; 2]) -> Panel {
    let (sin, cos) = sin_cos(bend.angle_deg);
    let (out, normal) = (from.along(bend.out), from.normal);
    let turn = if bend.up { 1.0 } else { -1.0 };
    // The upper face is the inside of a bend that folds up and the outside of the other.
    let radius = if bend.up { bend.radius } else { bend.radius + thickness };
    Panel {
        origin: tidy3(from.point(bend.at) + out * (radius * sin) + normal * (turn * radius * (1.0 - cos))),
        x: settled(from.along(bend.along)),
        y: settled(out * cos + normal * (turn * sin)),
        normal: settled(normal * cos + out * (-turn * sin)),
        skins,
    }
}
