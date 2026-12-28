//! The forms of the parting plane and of what stands on it: what they hold before and after
//! their face is picked, their fields and their controls.

use soliddraft_kernel_api::{FaceId, SurfaceKind, Vec3};
use soliddraft_model::plastic::{
    BossFeature, BossHole, LipFeature, PartingFeature, PlasticStart, RibEnds, RibFeature, RibThickness,
    START_CLEARANCE, START_RIB_SHARE, SnapFeature, SnapPlace,
};
use soliddraft_model::sketch::P2;
use soliddraft_model::{FaceRef, FeatureId, Generator};

use super::{Plastic, PlasticKind};
use crate::document::{Document, FeatureKind, fmt_mm};
use crate::feature_forms::{Key, number, readout};
use crate::form_bar::Field;
use crate::number_field::NumberField;

/// What the form of a feature on the parting plane holds, before and after its start is
/// picked.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlasticForm {
    pub part: Plastic,
    /// Its face is picked, or the parting plane chosen.
    pub picked: bool,
}

/// Stands in for a face that is not picked yet. A form with it makes no feature.
fn no_face() -> FaceRef {
    FaceRef {
        feature: FeatureId(0),
        generator: Generator::Other,
        ordinal: 0,
        of: Default::default(),
        fingerprint: soliddraft_model::FaceFingerprint {
            surface: SurfaceKind::Plane,
            normal: None,
            centroid: Vec3::ZERO,
            area: 0.0,
        },
        label: String::new(),
    }
}

impl PlasticForm {
    /// A new feature of this kind. None without a parting plane to stand on.
    pub fn new(doc: &Document, kind: PlasticKind) -> Option<Self> {
        let (parting, settings) = doc.model().parting()?;
        let start = PlasticStart::Parting { flip: false };
        let part = match kind {
            PlasticKind::Rib => Plastic::Rib(RibFeature {
                parting,
                start,
                from: P2::new(-10.0, 0.0),
                to: P2::new(10.0, 0.0),
                height: 10.0,
                thickness: RibThickness::Wall { percent: START_RIB_SHARE },
                ends: RibEnds::IntoWalls,
                draft_deg: None,
            }),
            PlasticKind::Boss => Plastic::Boss(BossFeature {
                parting,
                start,
                points: vec![P2::ZERO],
                diameter: 6.0,
                height: 10.0,
                hole: None,
                draft_deg: None,
            }),
            PlasticKind::Lip => Plastic::Lip(LipFeature {
                parting,
                face: no_face(),
                inset: None,
                width: settings.wall / 2.0,
                height: 1.5,
                clearance: START_CLEARANCE,
                groove: false,
                draft_deg: None,
            }),
            PlasticKind::Snap => Plastic::Snap(SnapFeature {
                parting,
                start,
                places: vec![SnapPlace { point: P2::ZERO, angle_deg: 0.0 }],
                width: 6.0,
                thickness: 1.2,
                length: 8.0,
                catch: 0.6,
                lead_deg: super::tools::START_LEAD,
                clearance: START_CLEARANCE,
                window: false,
                draft_deg: None,
            }),
        };
        Some(PlasticForm { part, picked: false })
    }

    /// The form of a feature already in the part.
    pub fn of(part: &Plastic) -> Self {
        PlasticForm { part: part.clone(), picked: true }
    }

    /// What it asks for before its start is picked.
    pub fn prompt(&self) -> &'static str {
        match self.part.kind() {
            PlasticKind::Lip => "Click the flat face the lip follows.",
            _ => "Click the flat face it stands on.",
        }
    }

    /// Takes a clicked face, and the place of the click in the face's sketch frame. The first
    /// click stands the feature there; more clicks on the same face place more. False when the
    /// face is not flat.
    pub fn pick(&mut self, doc: &Document, face: FaceId, at: Option<P2>) -> bool {
        let Some(reference) = doc.face_ref(face) else { return false };
        let again = self.picked && self.part.face() == Some(&reference);
        let first = !self.picked;
        self.part.set_face(reference);
        self.picked = true;
        let Some(at) = at else { return true };
        match &mut self.part {
            // The line runs across the click, and on to the walls.
            Plastic::Rib(rib) if first => {
                (rib.from, rib.to) = (P2::new(at.u - 10.0, at.v), P2::new(at.u + 10.0, at.v));
            }
            Plastic::Rib(rib) if again => rib.to = at,
            Plastic::Boss(boss) if first => boss.points = vec![at],
            Plastic::Boss(boss) if again => boss.points.push(at),
            Plastic::Snap(snap) if first || again => {
                // A new hook's catch points away from the middle of the face.
                let middle = doc.face_centre(face).unwrap_or(P2::ZERO);
                let (u, v) = (at.u - middle.u, at.v - middle.v);
                let angle_deg = match (u.abs() >= v.abs(), u >= 0.0, v >= 0.0) {
                    (true, true, _) => 0.0,
                    (true, false, _) => 180.0,
                    (false, _, true) => 90.0,
                    (false, _, false) => 270.0,
                };
                let place = SnapPlace { point: at, angle_deg };
                if first { snap.places = vec![place] } else { snap.places.push(place) }
            }
            _ => {}
        }
        true
    }

    /// The feature the form makes, once its start is picked.
    pub fn feature(&self) -> Option<FeatureKind> {
        self.picked.then(|| FeatureKind::Plastic(self.part.clone()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlasticKey {
    Source,
    Offset,
    TiltX,
    TiltY,
    Draft,
    Wall,
    Start,
    From,
    To,
    Places,
    Diameter,
    Width,
    Height,
    Thickness,
    Length,
    Catch,
    LeadIn,
    Strain,
    Ends,
    Hole,
    Inset,
    Clearance,
    Other,
    OwnDraft,
}

/// What the controls read from the part: its draft and wall.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Facts {
    draft: f64,
    wall: f64,
}

pub(crate) fn facts(doc: &Document) -> Facts {
    doc.model().parting().map(|(_, p)| Facts { draft: p.draft_deg, wall: p.wall }).unwrap_or_default()
}

fn field(key: PlasticKey, label: &str, group: &'static str) -> Field<Key> {
    Field::new(Key::Plastic(key), label, group, 160.0)
}

/// The parting plane form's fields.
pub(crate) fn parting_fields() -> Vec<Field<Key>> {
    use PlasticKey::*;
    vec![
        field(Source, "Plane", "Plane"),
        field(Offset, "Offset", "Plane"),
        field(TiltX, "Tilt about X", "Tilt").sheet(),
        field(TiltY, "Tilt about Y", "Tilt").sheet(),
        field(Draft, "Draft", "Part"),
        field(Wall, "Wall", "Part"),
    ]
}

/// The fields of a feature on the parting plane.
pub(crate) fn fields(form: &PlasticForm) -> Vec<Field<Key>> {
    use PlasticKey::*;
    let mut fields = vec![field(Start, "", "Stands on")];
    match &form.part {
        Plastic::Rib(_) => fields.extend([
            field(Height, "Height", "Size"),
            field(Thickness, "Thickness", "Size"),
            field(From, "From", "Line"),
            field(To, "To", "Line"),
            field(Ends, "", "Line"),
        ]),
        Plastic::Boss(b) => fields.extend([
            field(Diameter, "Diameter", "Size"),
            field(Height, "Height", "Size"),
            field(Hole, "", "Hole").count(if b.hole.is_some() { 3 } else { 1 }),
            field(Places, "", "Places").count(b.points.len() + 1),
        ]),
        Plastic::Lip(_) => fields.extend([
            field(Width, "Width", "Size"),
            field(Height, "Height", "Size"),
            field(Other, "", "Size"),
            field(Inset, "", "Position"),
            field(Clearance, "Clearance", "Position"),
        ]),
        Plastic::Snap(s) => fields.extend([
            field(Length, "Length", "Size"),
            field(Thickness, "Thickness", "Size"),
            field(Width, "Width", "Size"),
            field(Catch, "Catch", "Size"),
            field(LeadIn, "Lead-in", "Size"),
            field(Strain, "Stretch", "Size"),
            field(Other, "", "Window"),
            field(Clearance, "Clearance", "Window"),
            field(Places, "", "Places").count(s.places.len() + 1),
        ]),
    }
    fields.push(field(OwnDraft, "", "Draft"));
    fields
}

fn value(ui: &mut egui::Ui, label: &str, unit: &str, held: &mut f64, range: std::ops::RangeInclusive<f64>) {
    number(ui, label, unit, NumberField::new(held).speed(0.1).range(range).max_decimals(3));
}

fn size(ui: &mut egui::Ui, label: &str, held: &mut f64) {
    value(ui, label, "mm", held, 0.01..=100_000.0);
}

fn degrees(ui: &mut egui::Ui, label: &str, held: &mut f64, range: std::ops::RangeInclusive<f64>) {
    value(ui, label, "°", held, range);
}

/// A field inside a group of them, with its name beside it.
fn named(ui: &mut egui::Ui, name: &str, field: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        note(ui, name);
        field(ui);
    });
}

fn note(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(egui::RichText::new(text).size(crate::theme::text::SMALL).color(crate::theme::muted()));
}

fn place(ui: &mut egui::Ui, name: &str, p: &mut P2) {
    ui.horizontal(|ui| {
        crate::properties::coord(ui, &format!("{name} X"), "X", &mut p.u);
        crate::properties::coord(ui, &format!("{name} Y"), "Y", &mut p.v);
    });
}

/// Draws a field of the parting plane's form.
pub(crate) fn render_parting(
    ui: &mut egui::Ui,
    key: PlasticKey,
    parting: &mut PartingFeature,
    planes: &[(FeatureId, String)],
) {
    match key {
        PlasticKey::Source => {
            let mut plane = crate::feature_forms::source_plane(&parting.plane);
            let offset = parting.plane.offset();
            crate::properties::plane_combo(ui, "parting_plane_source", &mut plane, planes);
            crate::feature_forms::set_source(&mut parting.plane, plane, offset);
        }
        PlasticKey::Offset => {
            let mut offset = parting.plane.offset();
            let plane = crate::feature_forms::source_plane(&parting.plane);
            value(ui, "Offset", "mm", &mut offset, -100_000.0..=100_000.0);
            crate::feature_forms::set_source(&mut parting.plane, plane, offset);
        }
        PlasticKey::TiltX => degrees(ui, "Tilt about X", &mut parting.tilt_x_deg, -89.0..=89.0),
        PlasticKey::TiltY => degrees(ui, "Tilt about Y", &mut parting.tilt_y_deg, -89.0..=89.0),
        PlasticKey::Draft => degrees(ui, "Draft", &mut parting.draft_deg, 0.0..=44.0),
        PlasticKey::Wall => size(ui, "Wall", &mut parting.wall),
        _ => {}
    }
}

/// Draws a field of the form of a feature on the parting plane.
pub(crate) fn render(ui: &mut egui::Ui, key: PlasticKey, form: &mut PlasticForm, facts: Facts) {
    match key {
        PlasticKey::Start => return start(ui, form),
        PlasticKey::OwnDraft => {
            let draft = form.part.draft_mut();
            let mut on = draft.is_some();
            if crate::look::tick(ui, &mut on, "Set its own draft").changed() {
                *draft = on.then_some(facts.draft);
            }
            match draft {
                Some(draft) => named(ui, "Draft", |ui| degrees(ui, "Draft", draft, 0.0..=44.0)),
                None => note(ui, format!("The part's: {}°", fmt_mm(facts.draft))),
            }
            return;
        }
        _ => {}
    }
    match &mut form.part {
        Plastic::Rib(rib) => match key {
            PlasticKey::Height => size(ui, "Height", &mut rib.height),
            PlasticKey::Thickness => {
                let foot = rib.foot(facts.wall);
                let mut share = matches!(rib.thickness, RibThickness::Wall { .. });
                if crate::look::tick(ui, &mut share, "Share of the wall").changed() {
                    rib.thickness = if share {
                        RibThickness::Wall { percent: (foot / facts.wall * 100.0).round() }
                    } else {
                        RibThickness::Length { thickness: foot }
                    };
                }
                match &mut rib.thickness {
                    RibThickness::Wall { percent } => {
                        value(ui, "Thickness", "%", percent, 1.0..=1000.0);
                        note(ui, format!("{} mm of a {} mm wall", fmt_mm(foot), fmt_mm(facts.wall)));
                    }
                    RibThickness::Length { thickness } => size(ui, "Thickness", thickness),
                }
            }
            PlasticKey::From => place(ui, "rib from", &mut rib.from),
            PlasticKey::To => place(ui, "rib to", &mut rib.to),
            PlasticKey::Ends => {
                let mut walls = rib.ends == RibEnds::IntoWalls;
                if crate::look::tick(ui, &mut walls, "Run on into the walls").changed() {
                    rib.ends = if walls { RibEnds::IntoWalls } else { RibEnds::AsDrawn };
                }
            }
            _ => {}
        },
        Plastic::Boss(boss) => match key {
            PlasticKey::Diameter => size(ui, "Diameter", &mut boss.diameter),
            PlasticKey::Height => size(ui, "Height", &mut boss.height),
            PlasticKey::Hole => {
                let mut on = boss.hole.is_some();
                if crate::look::tick(ui, &mut on, "Screw hole").changed() {
                    let hole = BossHole { diameter: boss.diameter * 0.4, depth: boss.height * 0.8 };
                    boss.hole = on.then_some(hole);
                }
                if let Some(hole) = &mut boss.hole {
                    named(ui, "Diameter", |ui| size(ui, "Hole diameter", &mut hole.diameter));
                    named(ui, "Depth", |ui| size(ui, "Hole depth", &mut hole.depth));
                }
            }
            PlasticKey::Places => {
                rows(ui, "Boss", &mut boss.points, P2::ZERO, place);
            }
            _ => {}
        },
        Plastic::Lip(lip) => match key {
            PlasticKey::Width => size(ui, "Width", &mut lip.width),
            PlasticKey::Height => size(ui, "Height", &mut lip.height),
            PlasticKey::Other => {
                crate::look::tick(ui, &mut lip.groove, "Cut the groove for it instead");
            }
            PlasticKey::Inset => {
                let inside = lip.inset_for(facts.wall);
                let mut own = lip.inset.is_some();
                if crate::look::tick(ui, &mut own, "Set the inset").changed() {
                    lip.inset = own.then_some(inside);
                }
                match &mut lip.inset {
                    Some(inset) => value(ui, "Inset", "mm", inset, 0.0..=100_000.0),
                    None => note(ui, format!("{} mm: the wall and the clearance", fmt_mm(inside))),
                }
            }
            PlasticKey::Clearance => value(ui, "Clearance", "mm", &mut lip.clearance, 0.0..=1000.0),
            _ => {}
        },
        Plastic::Snap(snap) => match key {
            PlasticKey::Length => size(ui, "Length", &mut snap.length),
            PlasticKey::Thickness => size(ui, "Thickness", &mut snap.thickness),
            PlasticKey::Width => size(ui, "Width", &mut snap.width),
            PlasticKey::Catch => size(ui, "Catch", &mut snap.catch),
            PlasticKey::LeadIn => degrees(ui, "Lead-in", &mut snap.lead_deg, 10.0..=80.0),
            PlasticKey::Strain => {
                readout(ui, format!("{:.1}%", snap.strain_percent()));
                note(ui, "How far the plastic stretches as the hook snaps in");
            }
            PlasticKey::Other => {
                crate::look::tick(ui, &mut snap.window, "Cut the windows for them instead");
            }
            PlasticKey::Clearance => value(ui, "Clearance", "mm", &mut snap.clearance, 0.0..=1000.0),
            PlasticKey::Places => {
                let new = SnapPlace { point: P2::ZERO, angle_deg: 0.0 };
                rows(ui, "Hook", &mut snap.places, new, |ui, name, p| {
                    place(ui, name, &mut p.point);
                    named(ui, "Direction", |ui| {
                        degrees(ui, &format!("{name} direction"), &mut p.angle_deg, -360.0..=360.0);
                    });
                });
            }
            _ => {}
        },
    }
}

fn start(ui: &mut egui::Ui, form: &mut PlasticForm) {
    if !form.picked {
        readout(ui, form.prompt());
    } else if let Some(face) = form.part.face() {
        readout(ui, if face.label.is_empty() { "Face".to_owned() } else { face.label.clone() });
    }
    let start = match &mut form.part {
        Plastic::Rib(r) => &mut r.start,
        Plastic::Boss(b) => &mut b.start,
        Plastic::Snap(s) => &mut s.start,
        Plastic::Lip(_) => return,
    };
    let mut on = form.picked && matches!(start, PlasticStart::Parting { .. });
    if crate::look::tick(ui, &mut on, "On the parting plane").changed() {
        *start = PlasticStart::Parting { flip: false };
        form.picked = on;
    }
    if on && let PlasticStart::Parting { flip } = start {
        crate::look::tick(ui, flip, "Other side of the plane");
    }
}

/// A list of places, each with its controls and a button that takes it out, and one that adds
/// another. The last one stays.
fn rows<T>(ui: &mut egui::Ui, what: &str, held: &mut Vec<T>, new: T, mut row: impl FnMut(&mut egui::Ui, &str, &mut T)) {
    let only = held.len() == 1;
    let mut removed = None;
    for (i, item) in held.iter_mut().enumerate() {
        let name = format!("{what} {}", i + 1);
        ui.horizontal(|ui| {
            note(ui, &name);
            let remove = ui.add_enabled(!only, egui::Button::new("×").small());
            let label = format!("Remove {}", name.to_lowercase());
            remove.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !only, &label));
            if remove.clicked() {
                removed = Some(i);
            }
        });
        row(ui, &name, item);
    }
    if let Some(i) = removed {
        held.remove(i);
    }
    if ui.button(format!("Add {}", what.to_lowercase())).clicked() {
        held.push(new);
    }
}
