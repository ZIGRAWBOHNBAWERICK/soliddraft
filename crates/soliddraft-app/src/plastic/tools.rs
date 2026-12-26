//! What the plastic part commands do: their lines for scripts and agents, the same lines read
//! back from a part, and the draft check as an answer.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use soliddraft_kernel_api::Plane;
use soliddraft_model::plastic::{
    BossFeature, BossHole, CheckedFace, LipFeature, PartingFeature, PlasticStart, RibEnds, RibFeature, RibThickness,
    START_CLEARANCE, START_RIB_SHARE, SnapFeature, SnapPlace, Verdict,
};
use soliddraft_model::sketch::P2;
use soliddraft_model::{FaceRef, FeatureId as ModelId, PlaneRef};

use super::{Plastic, PlasticKind};
use crate::command_tools::{OnPlane, face_by_name, feature_by_name, sketch_plane, to_plane};
use crate::document::{Command, Document, FeatureId, FeatureKind, fmt_mm};

/// The slope a new snap hook's lead-in starts with, in degrees from the pull.
pub const START_LEAD: f64 = 30.0;

/// What a start is called when it is the parting plane.
pub const PARTING: &str = "parting";

fn is_false(b: &bool) -> bool {
    !*b
}

/// Sets the part's parting plane, draft and wall, or changes them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartingLine {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plane: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tilt_x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tilt_y: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall: Option<f64>,
}

impl PartingLine {
    pub(crate) fn command(&self, doc: &Document) -> Result<Command, String> {
        let saved = doc.model().parting().map(|(id, parting)| (u64::from(id.0), parting.clone()));
        let source = |offset: f64| {
            let name = self.plane.as_deref().unwrap_or("Top plane");
            sketch_plane(doc, name, offset).map(|plane| plane.to_model())
        };
        let mut parting = match &saved {
            None => PartingFeature::on(source(self.offset.unwrap_or(0.0))?),
            Some((_, saved)) if self.plane.is_none() && self.offset.is_none() => saved.clone(),
            Some((_, saved)) => {
                let offset = self.offset.unwrap_or_else(|| saved.plane.offset());
                let plane = match self.plane {
                    Some(_) => source(offset)?,
                    None => moved(&saved.plane, offset),
                };
                PartingFeature { plane, ..saved.clone() }
            }
        };
        parting.tilt_x_deg = self.tilt_x.unwrap_or(parting.tilt_x_deg);
        parting.tilt_y_deg = self.tilt_y.unwrap_or(parting.tilt_y_deg);
        parting.draft_deg = self.draft.unwrap_or(parting.draft_deg);
        parting.wall = self.wall.unwrap_or(parting.wall);
        if let Some(problem) = parting.problem() {
            return Err(problem);
        }
        let kind = FeatureKind::Parting(parting);
        Ok(match saved {
            Some((id, _)) => Command::EditFeature { id, kind },
            None => Command::AddFeature(kind),
        })
    }

    pub(crate) fn describe(&self) -> (String, String) {
        let mut said: Vec<String> = self.plane.iter().map(|plane| format!("on {plane}")).collect();
        for (value, unit, what) in [
            (self.offset, " mm", "offset"),
            (self.tilt_x, "°", "tilt about X"),
            (self.tilt_y, "°", "tilt about Y"),
            (self.draft, "°", "draft"),
            (self.wall, " mm", "wall"),
        ] {
            said.extend(value.map(|v| format!("{}{unit} {what}", fmt_mm(v))));
        }
        ("Parting plane".into(), said.join(", "))
    }
}

/// The same source with another offset.
fn moved(plane: &soliddraft_model::SketchPlane, to: f64) -> soliddraft_model::SketchPlane {
    use soliddraft_model::SketchPlane as S;
    match plane.clone() {
        S::Feature { feature, .. } => S::Feature { feature, offset: to },
        S::Datum { datum, .. } => S::Datum { datum, offset: to },
        S::Face { face } | S::FaceOffset { face, .. } => S::FaceOffset { face, offset: to },
        S::Context { context, .. } => S::Context { context, offset: to },
    }
}

/// What every line that builds on the parting plane states besides its sizes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StandsLine {
    /// The feature to change; none adds one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
    /// A face's name, or `parting`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    /// Rise the other way from the parting plane, or the plane's own way again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flip: Option<bool>,
    /// Its own draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<f64>,
    /// Goes back to the part's draft.
    #[serde(default, skip_serializing_if = "is_false")]
    pub part_draft: bool,
}

/// A line's saved feature, its start and that start's sketch frame.
struct Stands {
    id: Option<FeatureId>,
    saved: Option<Plastic>,
    parting: ModelId,
    start: Option<PlasticStart>,
    draft: Option<f64>,
}

impl StandsLine {
    fn read(&self, doc: &Document, kind: PlasticKind) -> Result<Stands, String> {
        let (parting, _) = doc.model().parting().ok_or("Add a `parting_plane` first; it holds the part's draft")?;
        let saved = match &self.feature {
            None => None,
            Some(name) => {
                let id = feature_by_name(doc, name)?;
                match doc.feature(id).map(|f| &f.kind) {
                    Some(FeatureKind::Plastic(saved)) if saved.kind() == kind => Some((id, saved.clone())),
                    _ => return Err(format!("{name} is not a {}", kind.noun())),
                }
            }
        };
        let kept = saved.as_ref().and_then(|(_, saved)| saved.start());
        let start = match self.start.as_deref().map(str::trim) {
            None => kept.cloned(),
            Some(name) if name.eq_ignore_ascii_case(PARTING) => match kept {
                Some(PlasticStart::Parting { flip }) => Some(PlasticStart::Parting { flip: *flip }),
                _ => Some(PlasticStart::Parting { flip: false }),
            },
            Some(name) => Some(PlasticStart::Face { face: flat_face(doc, name)? }),
        };
        let start = match (start, self.flip) {
            (Some(PlasticStart::Parting { .. }), Some(flip)) => Some(PlasticStart::Parting { flip }),
            (_, Some(_)) => {
                return Err(format!("`flip` is for what stands on the parting plane; set `start` to `{PARTING}`"));
            }
            (start, None) => start,
        };
        let draft = match (&saved, self.draft, self.part_draft) {
            (_, Some(_), true) => return Err("Give a `draft` or go back to the part's, not both".into()),
            (_, Some(draft), false) => Some(draft),
            (Some((_, saved)), None, false) => *saved.clone().draft_mut(),
            (_, None, _) => None,
        };
        let (id, saved) = saved.unzip();
        Ok(Stands { id, saved, parting, start, draft })
    }

    fn describe(&self, kind: PlasticKind, mut said: Vec<String>) -> (String, String) {
        said.extend(self.start.as_ref().map(|start| format!("on {start}")));
        said.extend(self.draft.map(|d| format!("{}° draft", fmt_mm(d))));
        if self.part_draft {
            said.push("the part's draft".into());
        }
        (self.feature.as_ref().map_or_else(|| kind.title().to_owned(), |name| format!("Edit {name}")), said.join(", "))
    }
}

fn flat_face(doc: &Document, name: &str) -> Result<FaceRef, String> {
    let face = face_by_name(doc, name)
        .ok_or_else(|| format!("no face named `{name}`; `feature` lists each feature's faces by name"))?;
    doc.face_ref(face).ok_or_else(|| format!("`{name}` is not flat, so nothing can stand on it"))
}

/// The sketch frame of a start, which points are given in.
pub(crate) fn frame(doc: &Document, start: &PlasticStart) -> Option<Plane> {
    let model = doc.model();
    let (parting, _) = model.parting()?;
    match start {
        PlasticStart::Parting { .. } => model.reference_plane(parting),
        PlasticStart::Face { face } => model
            .live_bodies()
            .into_iter()
            .find_map(|(_, body)| model.plane_of(&PlaneRef::Face { face: face.clone() }, body).ok()),
    }
}

impl Stands {
    fn command(self, made: Plastic) -> Result<Command, String> {
        if let Some(problem) = made.problem() {
            return Err(problem);
        }
        let kind = FeatureKind::Plastic(made);
        Ok(match self.id {
            Some(id) => Command::EditFeature { id, kind },
            None => Command::AddFeature(kind),
        })
    }

    /// The start asked for or the saved one, or a complaint.
    fn start(&self) -> Result<PlasticStart, String> {
        self.start.clone().ok_or_else(|| {
            format!("Say where it stands with `start`: a flat face's name, or `{PARTING}` for the parting plane")
        })
    }
}

fn point(doc: &Document, start: &PlasticStart, p: OnPlane, what: &str) -> Result<P2, String> {
    let plane = frame(doc, start).ok_or("the face it stands on is not in the part now")?;
    to_plane(&plane, p, what)
}

fn needed<T>(value: Option<T>, name: &str) -> Result<T, String> {
    value.ok_or_else(|| format!("missing `{name}`"))
}

/// Adds a rib or changes one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RibLine {
    #[serde(flatten)]
    pub stands: StandsLine,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<OnPlane>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<OnPlane>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    /// Percent of the part's wall.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall_percent: Option<f64>,
    /// Millimetres, instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<RibEnds>,
}

impl RibLine {
    pub(crate) fn command(&self, doc: &Document) -> Result<Command, String> {
        let stands = self.stands.read(doc, PlasticKind::Rib)?;
        let saved = match &stands.saved {
            Some(Plastic::Rib(rib)) => Some(rib.clone()),
            _ => None,
        };
        let start = stands.start()?;
        let end = |given: Option<OnPlane>, kept: Option<P2>, name: &str| match given {
            Some(p) => point(doc, &start, p, name),
            None => needed(kept, name),
        };
        let thickness = match (self.wall_percent, self.thickness) {
            (Some(_), Some(_)) => return Err("Give a rib `wall_percent` or `thickness`, not both".into()),
            (Some(percent), None) => RibThickness::Wall { percent },
            (None, Some(thickness)) => RibThickness::Length { thickness },
            (None, None) => saved.as_ref().map_or(RibThickness::Wall { percent: START_RIB_SHARE }, |r| r.thickness),
        };
        let rib = RibFeature {
            parting: stands.parting,
            from: end(self.from, saved.as_ref().map(|r| r.from), "from")?,
            to: end(self.to, saved.as_ref().map(|r| r.to), "to")?,
            height: needed(self.height.or(saved.as_ref().map(|r| r.height)), "height")?,
            thickness,
            ends: self.ends.or(saved.as_ref().map(|r| r.ends)).unwrap_or_default(),
            draft_deg: stands.draft,
            start,
        };
        stands.command(Plastic::Rib(rib))
    }

    pub(crate) fn describe(&self) -> (String, String) {
        let mut said: Vec<String> = self.height.map(|h| format!("{} mm high", fmt_mm(h))).into_iter().collect();
        said.extend(self.wall_percent.map(|p| format!("{}% of the wall", fmt_mm(p))));
        said.extend(self.thickness.map(|t| format!("{} mm thick", fmt_mm(t))));
        self.stands.describe(PlasticKind::Rib, said)
    }
}

/// Adds bosses or changes them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BossLine {
    #[serde(flatten)]
    pub stands: StandsLine,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<OnPlane>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diameter: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hole_diameter: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hole_depth: Option<f64>,
    /// Takes the hole out.
    #[serde(default, skip_serializing_if = "is_false")]
    pub plain: bool,
}

impl BossLine {
    pub(crate) fn command(&self, doc: &Document) -> Result<Command, String> {
        let stands = self.stands.read(doc, PlasticKind::Boss)?;
        let saved = match &stands.saved {
            Some(Plastic::Boss(boss)) => Some(boss.clone()),
            _ => None,
        };
        let start = stands.start()?;
        let points = match &self.points {
            Some(points) => points
                .iter()
                .enumerate()
                .map(|(i, p)| point(doc, &start, *p, &format!("boss {}", i + 1)))
                .collect::<Result<_, _>>()?,
            None => needed(saved.as_ref().map(|b| b.points.clone()), "points")?,
        };
        let kept = saved.as_ref().and_then(|b| b.hole);
        let hole = match (self.hole_diameter.or(kept.map(|h| h.diameter)), self.hole_depth.or(kept.map(|h| h.depth))) {
            _ if self.plain => None,
            (Some(diameter), Some(depth)) => Some(BossHole { diameter, depth }),
            (None, None) => None,
            _ => return Err("A boss's hole needs `hole_diameter` and `hole_depth`".into()),
        };
        let boss = BossFeature {
            parting: stands.parting,
            points,
            diameter: needed(self.diameter.or(saved.as_ref().map(|b| b.diameter)), "diameter")?,
            height: needed(self.height.or(saved.as_ref().map(|b| b.height)), "height")?,
            hole,
            draft_deg: stands.draft,
            start,
        };
        stands.command(Plastic::Boss(boss))
    }

    pub(crate) fn describe(&self) -> (String, String) {
        let mut said: Vec<String> = self.points.iter().map(|p| format!("{} placed", p.len())).collect();
        said.extend(self.diameter.map(|d| format!("Ø{} mm", fmt_mm(d))));
        said.extend(self.height.map(|h| format!("{} mm high", fmt_mm(h))));
        said.extend(self.hole_diameter.map(|d| format!("hole Ø{} mm", fmt_mm(d))));
        said.extend(self.hole_depth.map(|d| format!("hole {} mm deep", fmt_mm(d))));
        if self.plain {
            said.push("no hole".into());
        }
        self.stands.describe(PlasticKind::Boss, said)
    }
}

/// Adds a lip or its groove, or changes one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LipLine {
    #[serde(flatten)]
    pub stands: StandsLine,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inset: Option<f64>,
    /// Goes back to the inset the wall and the clearance give.
    #[serde(default, skip_serializing_if = "is_false")]
    pub wall_inset: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groove: Option<bool>,
}

impl LipLine {
    pub(crate) fn command(&self, doc: &Document) -> Result<Command, String> {
        let stands = self.stands.read(doc, PlasticKind::Lip)?;
        let saved = match &stands.saved {
            Some(Plastic::Lip(lip)) => Some(lip.clone()),
            _ => None,
        };
        let face = match (&stands.start, &saved) {
            (Some(PlasticStart::Face { face }), _) => face.clone(),
            (None, Some(lip)) => lip.face.clone(),
            _ => return Err("A lip follows a face's outline: name a flat face with `start`".into()),
        };
        let lip = LipFeature {
            parting: stands.parting,
            face,
            inset: match (self.inset, self.wall_inset) {
                (Some(_), true) => return Err("Give an `inset` or go back to the wall's, not both".into()),
                (inset, false) => inset.or(saved.as_ref().and_then(|l| l.inset)),
                (None, true) => None,
            },
            width: needed(self.width.or(saved.as_ref().map(|l| l.width)), "width")?,
            height: needed(self.height.or(saved.as_ref().map(|l| l.height)), "height")?,
            clearance: self.clearance.or(saved.as_ref().map(|l| l.clearance)).unwrap_or(START_CLEARANCE),
            groove: self.groove.or(saved.as_ref().map(|l| l.groove)).unwrap_or(false),
            draft_deg: stands.draft,
        };
        stands.command(Plastic::Lip(lip))
    }

    pub(crate) fn describe(&self) -> (String, String) {
        let mut said: Vec<String> = Vec::new();
        for (value, what) in
            [(self.width, "wide"), (self.height, "high"), (self.inset, "in"), (self.clearance, "clearance")]
        {
            said.extend(value.map(|v| format!("{} mm {what}", fmt_mm(v))));
        }
        if self.wall_inset {
            said.push("the wall's inset".into());
        }
        if self.groove == Some(true) {
            said.push("as a groove".into());
        }
        self.stands.describe(PlasticKind::Lip, said)
    }
}

/// One hook of a line.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapPlaceLine {
    pub point: OnPlane,
    #[serde(default)]
    pub angle: f64,
}

/// Adds snap hooks or their windows, or changes them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SnapLine {
    #[serde(flatten)]
    pub stands: StandsLine,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub places: Option<Vec<SnapPlaceLine>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catch: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_in: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<bool>,
}

impl SnapLine {
    pub(crate) fn command(&self, doc: &Document) -> Result<Command, String> {
        let stands = self.stands.read(doc, PlasticKind::Snap)?;
        let saved = match &stands.saved {
            Some(Plastic::Snap(snap)) => Some(snap.clone()),
            _ => None,
        };
        let start = stands.start()?;
        let places = match &self.places {
            Some(places) => places
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let point = point(doc, &start, p.point, &format!("hook {}", i + 1))?;
                    Ok(SnapPlace { point, angle_deg: p.angle })
                })
                .collect::<Result<_, String>>()?,
            None => needed(saved.as_ref().map(|s| s.places.clone()), "places")?,
        };
        let size = |given: Option<f64>, kept: fn(&SnapFeature) -> f64, name: &str| {
            needed(given.or(saved.as_ref().map(kept)), name)
        };
        let snap = SnapFeature {
            parting: stands.parting,
            places,
            width: size(self.width, |s| s.width, "width")?,
            thickness: size(self.thickness, |s| s.thickness, "thickness")?,
            length: size(self.length, |s| s.length, "length")?,
            catch: size(self.catch, |s| s.catch, "catch")?,
            lead_deg: self.lead_in.or(saved.as_ref().map(|s| s.lead_deg)).unwrap_or(START_LEAD),
            clearance: self.clearance.or(saved.as_ref().map(|s| s.clearance)).unwrap_or(START_CLEARANCE),
            window: self.window.or(saved.as_ref().map(|s| s.window)).unwrap_or(false),
            draft_deg: stands.draft,
            start,
        };
        stands.command(Plastic::Snap(snap))
    }

    pub(crate) fn describe(&self) -> (String, String) {
        let mut said: Vec<String> = self.places.iter().map(|p| format!("{} placed", p.len())).collect();
        for (value, what) in [
            (self.width, "wide"),
            (self.thickness, "thick"),
            (self.length, "long"),
            (self.catch, "catch"),
            (self.clearance, "clearance"),
        ] {
            said.extend(value.map(|v| format!("{} mm {what}", fmt_mm(v))));
        }
        if self.window == Some(true) {
            said.push("as windows".into());
        }
        self.stands.describe(PlasticKind::Snap, said)
    }
}

fn set(out: &mut Map<String, Value>, key: &str, value: impl Into<Value>) {
    out.insert(key.to_owned(), value.into());
}

/// The parting plane as its command states it. `plane` names what it is taken from.
pub(crate) fn parting_line(p: &PartingFeature, plane: &str) -> Value {
    let mut out = Map::new();
    set(&mut out, "plane", plane);
    for (key, value) in [("offset", p.plane.offset()), ("tilt_x", p.tilt_x_deg), ("tilt_y", p.tilt_y_deg)] {
        if value != 0.0 {
            set(&mut out, key, value);
        }
    }
    set(&mut out, "draft", p.draft_deg);
    set(&mut out, "wall", p.wall);
    Value::Object(out)
}

/// A plastic feature as its command states it. `face` names the face it stands on.
pub(crate) fn line(part: &Plastic, face: Option<&str>) -> Value {
    let own = |p: P2| json!([p.u, p.v]);
    let mut out = Map::new();
    let start = |out: &mut Map<String, Value>, start: &PlasticStart| match start {
        PlasticStart::Parting { flip } => {
            set(out, "start", PARTING);
            if *flip {
                set(out, "flip", true);
            }
        }
        PlasticStart::Face { .. } => set(out, "start", face.unwrap_or_default()),
    };
    match part {
        Plastic::Rib(r) => {
            start(&mut out, &r.start);
            set(&mut out, "from", own(r.from));
            set(&mut out, "to", own(r.to));
            set(&mut out, "height", r.height);
            match r.thickness {
                RibThickness::Wall { percent } => set(&mut out, "wall_percent", percent),
                RibThickness::Length { thickness } => set(&mut out, "thickness", thickness),
            }
            if r.ends != RibEnds::default() {
                set(&mut out, "ends", json!(r.ends));
            }
        }
        Plastic::Boss(b) => {
            start(&mut out, &b.start);
            set(&mut out, "points", b.points.iter().map(|p| own(*p)).collect::<Vec<_>>());
            set(&mut out, "diameter", b.diameter);
            set(&mut out, "height", b.height);
            if let Some(hole) = b.hole {
                set(&mut out, "hole_diameter", hole.diameter);
                set(&mut out, "hole_depth", hole.depth);
            }
        }
        Plastic::Lip(l) => {
            set(&mut out, "start", face.unwrap_or_default());
            set(&mut out, "width", l.width);
            set(&mut out, "height", l.height);
            if let Some(inset) = l.inset {
                set(&mut out, "inset", inset);
            }
            set(&mut out, "clearance", l.clearance);
            if l.groove {
                set(&mut out, "groove", true);
            }
        }
        Plastic::Snap(s) => {
            start(&mut out, &s.start);
            let places = s.places.iter().map(|p| json!({ "point": own(p.point), "angle": p.angle_deg }));
            set(&mut out, "places", places.collect::<Vec<_>>());
            for (key, value) in [
                ("width", s.width),
                ("thickness", s.thickness),
                ("length", s.length),
                ("catch", s.catch),
                ("lead_in", s.lead_deg),
                ("clearance", s.clearance),
            ] {
                set(&mut out, key, value);
            }
            if s.window {
                set(&mut out, "window", true);
            }
        }
    }
    if let Some(draft) = *part.clone().draft_mut() {
        set(&mut out, "draft", draft);
    }
    Value::Object(out)
}

/// A plastic feature's settings as the `feature` tool answers them.
pub(crate) fn params_json(part: &Plastic) -> Value {
    let mut said = line(part, part.face().map(|f| f.label.as_str()));
    said["type"] = part.kind().command().into();
    if let Plastic::Snap(snap) = part {
        said["strain_percent"] = json!((snap.strain_percent() * 1e4).round() / 1e4);
    }
    said
}

/// Why the check lists a face, for people.
pub(crate) fn why(face: &CheckedFace) -> &'static str {
    match face.verdict {
        Verdict::Passes => "enough draft",
        Verdict::TooSteep => "not enough draft",
        Verdict::Catch => "a snap hook's catch",
    }
}

/// An angle as people read it, with `about` when only the display could answer.
pub(crate) fn angle_text(face: &CheckedFace) -> String {
    format!("{}{}°", if face.estimated { "about " } else { "" }, fmt_mm((face.angle * 1000.0).round() / 1000.0))
}

/// The draft check as an answer. `angle` is the part's own draft when left out.
pub(crate) fn draft_check(doc: &Document, angle: Option<f64>) -> Result<Value, String> {
    let check = doc.model().check_draft(angle)?;
    let shown = |v: f64| (v * 1e6).round() / 1e6;
    let row =
        |f: &CheckedFace| json!({ "face": f.name, "angle": shown(f.angle), "why": why(f), "estimated": f.estimated });
    let passed = check.sloped().filter(|f| f.verdict == Verdict::Passes).count();
    Ok(json!({
        "angle": check.angle,
        "pull": [check.pull.x, check.pull.y, check.pull.z],
        "summary": check.summary(),
        "not_checked": soliddraft_model::plastic::NOT_CHECKED,
        "sloped_faces": check.sloped().count(),
        "passed": passed,
        "listed": check.listed().map(row).collect::<Vec<_>>(),
    }))
}

/// The draft of one face, for the assistant's measurement.
pub(crate) fn face_draft(doc: &Document, face: soliddraft_kernel_api::FaceId) -> Result<Value, String> {
    let check = doc.model().check_draft(None)?;
    let found = check.faces.iter().find(|f| f.face == face).ok_or("that face is not in the part now")?;
    Ok(json!({
        "face": found.name, "draft_deg": (found.angle * 1e6).round() / 1e6, "part_draft_deg": check.angle,
        "why": why(found), "estimated": found.estimated,
    }))
}
