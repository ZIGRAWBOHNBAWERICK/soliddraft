//! What the sheet metal commands do: recipe lines into flanges, and the flat pattern.

use crate::command_tools::{edge_ref, face_by_name, feature_by_name, positive};
use crate::document::{Document, EdgeRef, FeatureId, FeatureKind, fmt_mm};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soliddraft_model::sheet_metal::{
    BaseFlangeFeature, BendMeasure, BendRow, BendTable, DEFAULT_K_FACTOR, EdgeFlangeFeature, FlangeLength, FlatCurve,
    Relief, SheetSettings,
};

/// One measured bend as a recipe line states it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BendRowLine {
    pub thickness: f64,
    pub radius: f64,
    pub angle: f64,
    pub value: f64,
}

/// A bend table as a recipe line states it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BendTableLine {
    #[serde(default)]
    pub measure: BendMeasure,
    pub rows: Vec<BendRowLine>,
}

impl BendTableLine {
    fn table(&self) -> BendTable {
        let row =
            |r: &BendRowLine| BendRow { thickness: r.thickness, radius: r.radius, angle_deg: r.angle, value: r.value };
        BendTable { measure: self.measure, rows: self.rows.iter().map(row).collect() }
    }
}

/// Starts a sheet metal part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaseFlangeLine {
    /// The sketch's name, or `previous`.
    pub sketch: String,
    pub thickness: f64,
    pub radius: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k_factor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bend_table: Option<BendTableLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip: bool,
}

impl BaseFlangeLine {
    pub(crate) fn feature(&self, sketch: FeatureId) -> Result<BaseFlangeFeature, String> {
        let flange = BaseFlangeFeature {
            sketch: soliddraft_model::FeatureId(sketch as u32),
            sheet: SheetSettings {
                thickness: positive("thickness", self.thickness)?,
                radius: positive("inside radius", self.radius)?,
                k_factor: self.k_factor.unwrap_or(DEFAULT_K_FACTOR),
                table: self.bend_table.as_ref().map(BendTableLine::table),
            },
            width: self.width,
            flip: self.flip,
        };
        flange.problem().map_or(Ok(flange), Err)
    }

    pub(crate) fn describe(&self) -> (String, String) {
        (
            "Base flange".into(),
            format!("{}, {} mm sheet, R{}", self.sketch, fmt_mm(self.thickness), fmt_mm(self.radius)),
        )
    }
}

/// Changes the sheet settings. An absent setting stays as it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditBaseFlangeLine {
    pub feature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k_factor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bend_table: Option<BendTableLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flip: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clear_bend_table: bool,
}

impl EditBaseFlangeLine {
    pub(crate) fn edited(&self, doc: &Document) -> Result<(FeatureId, FeatureKind), String> {
        let id = feature_by_name(doc, &self.feature)?;
        let Some(FeatureKind::BaseFlange(mut flange)) = doc.feature(id).map(|f| f.kind.clone()) else {
            return Err(format!("{} is not a base flange", self.feature));
        };
        if self.clear_bend_table && self.bend_table.is_some() {
            return Err("Give a `bend_table` or clear it, not both".into());
        }
        let sheet = &mut flange.sheet;
        sheet.thickness = self.thickness.unwrap_or(sheet.thickness);
        sheet.radius = self.radius.unwrap_or(sheet.radius);
        sheet.k_factor = self.k_factor.unwrap_or(sheet.k_factor);
        if self.clear_bend_table {
            sheet.table = None;
        } else if let Some(table) = &self.bend_table {
            sheet.table = Some(table.table());
        }
        flange.width = self.width.or(flange.width);
        flange.flip = self.flip.unwrap_or(flange.flip);
        match flange.problem() {
            Some(problem) => Err(problem),
            None => Ok((id, FeatureKind::BaseFlange(flange))),
        }
    }

    pub(crate) fn describe(&self) -> (String, String) {
        let mut changes = Vec::new();
        for (what, value) in [("thickness", self.thickness), ("inside radius", self.radius), ("width", self.width)] {
            changes.extend(value.map(|v| format!("{what} {} mm", fmt_mm(v))));
        }
        changes.extend(self.k_factor.map(|k| format!("K factor {k}")));
        if self.bend_table.is_some() {
            changes.push("new bend table".into());
        }
        if self.clear_bend_table {
            changes.push("no bend table".into());
        }
        if self.flip.is_some() {
            changes.push("side".into());
        }
        (format!("Edit {}", self.feature), changes.join(", "))
    }
}

/// A setting an edge flange works out for itself when it is not given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlangeSetting {
    Radius,
    Width,
    Setback,
    Relief,
}

/// Folds an edge flange.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EdgeFlangeLine {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub between: Option<Vec<String>>,
    pub length: f64,
    #[serde(default)]
    pub length_from: FlangeLength,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setback: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relief: Option<Relief>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip: bool,
}

/// Changes an edge flange. An absent setting stays as it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditEdgeFlangeLine {
    pub feature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub between: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_from: Option<FlangeLength>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setback: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relief: Option<Relief>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flip: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reset: Vec<FlangeSetting>,
}

/// The edge a line names, by its own name or by the two faces that meet there.
fn picked_edge(
    doc: &Document,
    edge: Option<&String>,
    between: Option<&Vec<String>>,
) -> Result<Option<EdgeRef>, String> {
    let faces = match (edge, between.map(Vec::as_slice)) {
        (Some(edge), None) => return edge_ref(doc, edge).map(Some),
        (None, None) => return Ok(None),
        (None, Some([a, b])) => [a, b],
        _ => return Err("Name the edge with `edge`, or with the two faces that meet there in `between`".into()),
    };
    let mut ids = Vec::new();
    for name in faces {
        ids.push(
            face_by_name(doc, name)
                .ok_or_else(|| format!("no face named `{name}`; `feature` lists each feature's faces by name"))?,
        );
    }
    let topology = doc
        .model()
        .live_bodies()
        .into_iter()
        .filter_map(|(_, body)| doc.kernel().topology(body).ok())
        .find(|t| t.face(ids[0]).is_some())
        .ok_or("the part has no body")?;
    let shared: Vec<_> = topology.edges.iter().filter(|e| ids.iter().all(|f| e.faces.contains(f))).collect();
    match shared[..] {
        [edge] => doc.edge_ref(edge.id).map(Some).ok_or_else(|| "that edge cannot be named; pick another".into()),
        [] => Err(format!("`{}` and `{}` do not meet at an edge", faces[0], faces[1])),
        _ => Err(format!("`{}` and `{}` meet at several edges; name one with `edge`", faces[0], faces[1])),
    }
}

fn checked(flange: EdgeFlangeFeature) -> Result<EdgeFlangeFeature, String> {
    flange.problem().map_or(Ok(flange), Err)
}

impl EdgeFlangeLine {
    pub(crate) fn feature(&self, doc: &Document) -> Result<EdgeFlangeFeature, String> {
        let edge = picked_edge(doc, self.edge.as_ref(), self.between.as_ref())?
            .ok_or("Name the edge with `edge`, or with the two faces that meet there in `between`")?;
        checked(EdgeFlangeFeature {
            length_from: self.length_from,
            angle_deg: self.angle.unwrap_or(90.0),
            radius: self.radius,
            offset: self.offset.unwrap_or(0.0),
            width: self.width,
            setback: self.setback,
            relief: self.relief,
            flip: self.flip,
            ..EdgeFlangeFeature::new(edge, self.length)
        })
    }

    pub(crate) fn describe(&self) -> (String, String) {
        let edge = self.edge.clone().or_else(|| self.between.as_ref().map(|faces| faces.join(" and ")));
        let (length, angle) = (fmt_mm(self.length), fmt_mm(self.angle.unwrap_or(90.0)));
        ("Edge flange".into(), format!("{length} mm at {angle}° from {}", edge.unwrap_or_default()))
    }
}

impl EditEdgeFlangeLine {
    pub(crate) fn edited(&self, doc: &Document) -> Result<(FeatureId, FeatureKind), String> {
        let id = feature_by_name(doc, &self.feature)?;
        let Some(FeatureKind::EdgeFlange(mut flange)) = doc.feature(id).map(|f| f.kind.clone()) else {
            return Err(format!("{} is not an edge flange", self.feature));
        };
        if let Some(edge) = picked_edge(doc, self.edge.as_ref(), self.between.as_ref())? {
            flange.edge = Box::new(edge);
        }
        for setting in &self.reset {
            match setting {
                FlangeSetting::Radius => flange.radius = None,
                FlangeSetting::Width => flange.width = None,
                FlangeSetting::Setback => flange.setback = None,
                FlangeSetting::Relief => flange.relief = None,
            }
        }
        flange.length = self.length.unwrap_or(flange.length);
        flange.length_from = self.length_from.unwrap_or(flange.length_from);
        flange.angle_deg = self.angle.unwrap_or(flange.angle_deg);
        flange.radius = self.radius.or(flange.radius);
        flange.offset = self.offset.unwrap_or(flange.offset);
        flange.width = self.width.or(flange.width);
        flange.setback = self.setback.or(flange.setback);
        flange.relief = self.relief.or(flange.relief);
        flange.flip = self.flip.unwrap_or(flange.flip);
        Ok((id, FeatureKind::EdgeFlange(checked(flange)?)))
    }

    pub(crate) fn describe(&self) -> (String, String) {
        let mut changes = Vec::new();
        for (what, value) in [
            ("length", self.length),
            ("inside radius", self.radius),
            ("offset", self.offset),
            ("width", self.width),
            ("setback", self.setback),
        ] {
            changes.extend(value.map(|v| format!("{what} {} mm", fmt_mm(v))));
        }
        changes.extend(self.angle.map(|v| format!("angle {}°", fmt_mm(v))));
        changes.extend(self.relief.map(|r| format!("relief {} × {} mm", fmt_mm(r.width), fmt_mm(r.depth))));
        for (what, changed) in [
            ("edge", self.edge.is_some() || self.between.is_some()),
            ("what the length measures", self.length_from.is_some()),
            ("direction", self.flip.is_some()),
            ("settings put back", !self.reset.is_empty()),
        ] {
            if changed {
                changes.push(what.into());
            }
        }
        (format!("Edit {}", self.feature), changes.join(", "))
    }
}

/// A flange's row in the tree and its details.
pub(crate) fn summary(kind: &FeatureKind) -> String {
    match kind {
        FeatureKind::BaseFlange(b) => {
            format!("{} mm sheet, R{}", fmt_mm(b.sheet.thickness), fmt_mm(b.sheet.radius))
        }
        FeatureKind::EdgeFlange(e) => format!("{} mm, {}°", fmt_mm(e.length), fmt_mm(e.angle_deg)),
        _ => String::new(),
    }
}

/// A flange's settings as the `feature` tool answers them.
pub(crate) fn params_json(kind: &FeatureKind, sketch: &str) -> Value {
    match kind {
        FeatureKind::BaseFlange(b) => {
            let mut v = json!({
                "type": "base_flange", "sketch": sketch, "thickness": b.sheet.thickness, "radius": b.sheet.radius,
                "flip": b.flip,
            });
            match &b.sheet.table {
                Some(table) => {
                    let row = |r: &BendRow| json!({"thickness": r.thickness, "radius": r.radius, "angle": r.angle_deg, "value": r.value});
                    let rows: Vec<Value> = table.rows.iter().map(row).collect();
                    v["bend_table"] = json!({"measure": table.measure, "rows": rows});
                }
                None => v["k_factor"] = json!(b.sheet.k_factor),
            }
            if let Some(width) = b.width {
                v["width"] = json!(width);
            }
            v
        }
        FeatureKind::EdgeFlange(e) => {
            let mut v = json!({
                "type": "edge_flange", "edge": e.edge.label, "length": e.length, "length_from": e.length_from,
                "angle": e.angle_deg, "offset": e.offset, "flip": e.flip,
            });
            for (key, value) in [("radius", e.radius), ("width", e.width), ("setback", e.setback)] {
                if let Some(value) = value {
                    v[key] = json!(value);
                }
            }
            if let Some(relief) = e.relief {
                v["relief"] = json!(relief);
            }
            v
        }
        _ => Value::Null,
    }
}

/// Whether the part has a sheet to fold and unfold now: a base flange above the rollback
/// bar that is not suppressed.
pub(crate) fn is_sheet_metal(doc: &Document) -> bool {
    doc.model().base_flange().is_some()
}

const NOTHING_TO_UNFOLD: &str =
    "This part has no base flange, so there is nothing to unfold. Start one with base_flange.";

/// The flat pattern of the part as a full-size DXF, with its size across and up in mm.
pub(crate) fn flat_dxf(state: &crate::state::AppState) -> Result<(Vec<u8>, [f64; 2]), String> {
    state.export_ready()?;
    let pattern = state.doc.model().flat_pattern().ok_or(NOTHING_TO_UNFOLD)??;
    let bytes = soliddraft_drawing::export::flat::flat_dxf(&pattern).map_err(|e| e.to_string())?;
    Ok((bytes, pattern.size))
}

/// The flat size as a person reads it.
pub(crate) fn size_text([across, up]: [f64; 2]) -> String {
    // Three decimals, as the flat sizes of a bend are quoted.
    let mm = |v: f64| format!("{v:.3}").trim_end_matches('0').trim_end_matches('.').to_owned();
    format!("flat {} × {} mm", mm(across), mm(up))
}

/// The flat pattern of the part as it is now.
pub(crate) fn flat_pattern(doc: &Document) -> Result<Value, String> {
    let pattern = doc.model().flat_pattern().ok_or(NOTHING_TO_UNFOLD)??;
    let mm = |v: f64| {
        let v = (v * 1e6).round() / 1e6;
        if v == 0.0 { 0.0 } else { v }
    };
    let at = |p: &soliddraft_model::sketch::P2| json!([mm(p.u), mm(p.v)]);
    let curve = |c: &FlatCurve| match c {
        FlatCurve::Line { from, to } => json!({"type": "line", "from": at(from), "to": at(to)}),
        FlatCurve::Arc { center, radius, from, to, clockwise } => json!({
            "type": "arc", "center": at(center), "radius": mm(*radius), "from": at(from), "to": at(to),
            "clockwise": clockwise,
        }),
        FlatCurve::Circle { center, radius } => json!({"type": "circle", "center": at(center), "radius": mm(*radius)}),
        FlatCurve::Spline { degree, knots, points, weights } => json!({
            "type": "spline", "degree": degree, "knots": knots, "points": points.iter().map(at).collect::<Vec<_>>(),
            "weights": weights,
        }),
    };
    let chain = |curves: &Vec<FlatCurve>| curves.iter().map(curve).collect::<Vec<_>>();
    let bends: Vec<Value> = pattern
        .bends
        .iter()
        .map(|b| {
            json!({
                "feature": doc.feature(u64::from(b.feature.0)).map(|f| f.name.clone()),
                "from": at(&b.from), "to": at(&b.to), "direction": if b.up { "up" } else { "down" },
                "angle": mm(b.angle_deg), "radius": mm(b.radius), "allowance": mm(b.allowance),
            })
        })
        .collect();
    Ok(json!({
        "thickness": pattern.thickness,
        "size": pattern.size.map(mm),
        "outline": chain(&pattern.outline),
        "holes": pattern.holes.iter().map(chain).collect::<Vec<_>>(),
        "bends": bends,
    }))
}
