//! The `form` and `edit_form` verbs: a freeform shape from a box, a ring or a whole cage,
//! and the tools that pull it.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soliddraft_assistant::tools::schema::{array, boolean, integer, number, object, one_of, optional, string};
use soliddraft_form::{Axis, Cage, Edit, Num, Pull, Selection};
use soliddraft_kernel_api::{Kernel, form_bounds};

use crate::command_tools::feature_by_name;
use crate::document::{Command, Document, FeatureKind};

/// A box around the origin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoxStart {
    /// Its size along x, y and z.
    pub size: [f64; 3],
    /// The cage faces along each side; one when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faces: Option<[u32; 3]>,
}

/// A ring about the z axis.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RingStart {
    /// The diameter through the middle of the section.
    pub diameter: f64,
    /// The width of the section.
    pub width: f64,
    /// The height of the section.
    pub height: f64,
    /// The steps around the ring.
    pub around: u32,
    /// The faces across the width and the height; one each when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faces: Option<[u32; 2]>,
}

/// The `form` verb.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FormLine {
    /// Start from a box.
    #[serde(default, rename = "box", skip_serializing_if = "Option::is_none")]
    pub from_box: Option<BoxStart>,
    /// Start from a ring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ring: Option<RingStart>,
    /// Start from a whole cage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cage: Option<Cage>,
    /// The mirrors to keep from the start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirror: Vec<Axis>,
}

/// One change to a cage, as a script writes it. Points and faces go by their lasting numbers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FormChange {
    /// What to do.
    pub action: FormAction,
    /// The points it moves, turns or scales, or the one it places.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<u32>,
    /// Edges, each by its two points.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<[u32; 2]>,
    /// Faces.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faces: Vec<u32>,
    /// How far to move or pull out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<[f64; 3]>,
    /// Where to put the one point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<[f64; 3]>,
    /// How far to pull faces out along their own direction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<f64>,
    /// The direction of the line to turn about, or the axis a mirror is square to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<[f64; 3]>,
    /// The angle to turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degrees: Option<f64>,
    /// The point that stays in a turn or a scale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<[f64; 3]>,
    /// The scale along each axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub factors: Option<[f64; 3]>,
    /// Where a new loop crosses its edge, from 0 to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
    /// The mirror to keep or stop keeping.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<Axis>,
    /// Whether to keep that mirror; true when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    /// The overall size wanted along each axis; null keeps an axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[Option<f64>; 3]>,
}

/// What a [`FormChange`] does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormAction {
    /// Moves points, edges or faces `by`.
    Move,
    /// Turns them `degrees` about `axis`.
    Turn,
    /// Scales them by `factors`.
    Scale,
    /// Puts one point `to` a position.
    Place,
    /// Pulls `faces` out, by `distance` or `by`.
    PullOut,
    /// Adds a loop of edges across `edges`' one edge, `at` a fraction of it.
    AddLoop,
    /// Keeps or stops keeping `mirror`.
    Mirror,
    /// Sets the overall `size` of the smooth body.
    Resize,
}

/// The `edit_form` verb.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditFormLine {
    /// The freeform feature's name.
    pub feature: String,
    /// A new cage in place of the saved one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cage: Option<Cage>,
    /// Changes made in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<FormChange>,
}

/// A length, to the three decimals a tool writes.
fn length(value: f64) -> Result<Num, String> {
    Num::round(value).ok_or_else(|| "That number is too large.".to_owned())
}

fn lengths(values: [f64; 3]) -> Result<[Num; 3], String> {
    let [x, y, z] = values.map(length);
    Ok([x?, y?, z?])
}

/// An angle, a factor or a fraction, to nine decimals.
fn exact(value: f64) -> Result<Num, String> {
    Num::parse(&format!("{value:.9}")).ok_or_else(|| "That number is too large.".to_owned())
}

impl FormLine {
    /// The command it stands for.
    pub(crate) fn command(&self) -> Result<Command, String> {
        let mut cage = match (&self.from_box, &self.ring, &self.cage) {
            (Some(start), None, None) => Cage::box_cage(lengths(start.size)?, start.faces.unwrap_or([1, 1, 1])),
            (None, Some(ring), None) => Cage::ring(
                length(ring.diameter)?,
                length(ring.width)?,
                length(ring.height)?,
                ring.around,
                ring.faces.unwrap_or([1, 1]),
            ),
            (None, None, Some(cage)) => Ok(cage.clone()),
            _ => return Err("Give one of box, ring or cage.".into()),
        }
        .map_err(|refusal| refusal.to_string())?;
        for &axis in &self.mirror {
            cage = cage.apply(&Edit::Mirror { axis, on: true }).map_err(|refusal| refusal.to_string())?;
        }
        Ok(Command::AddFeature(FeatureKind::Form(soliddraft_model::FormFeature { cage })))
    }
}

impl FormChange {
    /// The tool it names, on `cage`.
    fn edit(&self, cage: &Cage, kernel: &dyn Kernel) -> Result<Edit, String> {
        let select = || Selection { points: self.points.clone(), edges: self.edges.clone(), faces: self.faces.clone() };
        let needs = |what: &str| format!("This change needs {what}.");
        Ok(match self.action {
            FormAction::Move => Edit::Move { select: select(), by: lengths(self.by.ok_or_else(|| needs("by"))?)? },
            FormAction::Turn => {
                let axis = self.axis.ok_or_else(|| needs("axis"))?;
                let [x, y, z] = axis.map(exact);
                Edit::Turn {
                    select: select(),
                    axis: [x?, y?, z?],
                    degrees: exact(self.degrees.ok_or_else(|| needs("degrees"))?)?,
                    about: self.about.map(lengths).transpose()?,
                }
            }
            FormAction::Scale => {
                let [x, y, z] = self.factors.ok_or_else(|| needs("factors"))?.map(exact);
                Edit::Scale { select: select(), factors: [x?, y?, z?], about: self.about.map(lengths).transpose()? }
            }
            FormAction::Place => {
                let [point] = self.points[..] else { return Err(needs("one point")) };
                Edit::Place { point, at: lengths(self.to.ok_or_else(|| needs("to"))?)? }
            }
            FormAction::PullOut => {
                let by = match (self.distance, self.by) {
                    (Some(distance), None) => Pull::Along(length(distance)?),
                    (None, Some(by)) => Pull::By(lengths(by)?),
                    _ => return Err(needs("distance or by")),
                };
                Edit::PullOut { faces: self.faces.clone(), by }
            }
            FormAction::AddLoop => {
                let [edge] = self.edges[..] else { return Err(needs("one edge")) };
                Edit::AddLoop { edge, at: exact(self.at.unwrap_or(0.5))? }
            }
            FormAction::Mirror => {
                Edit::Mirror { axis: self.mirror.ok_or_else(|| needs("mirror"))?, on: self.on.unwrap_or(true) }
            }
            FormAction::Resize => {
                let [x, y, z] = self.size.ok_or_else(|| needs("size"))?.map(|v| v.map(length).transpose());
                let body = form_bounds(&kernel.form_surface(cage).map_err(|error| error.to_string())?);
                Edit::Resize { body, to: [x?, y?, z?] }
            }
        })
    }
}

impl EditFormLine {
    /// The command it stands for.
    pub(crate) fn command(&self, doc: &Document) -> Result<Command, String> {
        let id = feature_by_name(doc, &self.feature)?;
        let Some(FeatureKind::Form(saved)) = doc.feature(id).map(|f| &f.kind) else {
            return Err(format!("{} is not a freeform shape", self.feature));
        };
        if self.cage.is_none() && self.changes.is_empty() {
            return Err("Give changes or a cage.".into());
        }
        let mut cage = self.cage.clone().unwrap_or_else(|| saved.cage.clone());
        for change in &self.changes {
            let edit = change.edit(&cage, doc.kernel().as_ref())?;
            cage = cage.apply(&edit).map_err(|refusal| refusal.to_string())?;
        }
        let kind = FeatureKind::Form(soliddraft_model::FormFeature { cage });
        Ok(Command::EditFeature { id, kind })
    }
}

fn three(what: &str) -> Value {
    array(number("component"), what)
}

fn ids(what: &str) -> Value {
    array(integer("number"), what)
}

fn pairs(what: &str) -> Value {
    array(array(integer("point"), "Two points"), what)
}

fn mirror_axis(what: &str) -> Value {
    one_of(&["x", "y", "z"], what)
}

/// The shared form of a whole cage.
fn cage_param() -> Value {
    let plane = object(&[
        ("axis", mirror_axis("The axis the plane is square to")),
        ("points", pairs("Positions in points of each point and its image")),
    ]);
    let mut cage = object(&[
        ("form", integer("1")),
        ("points", array(array(string("A decimal number, mm"), "x, y and z"), "The points")),
        ("point_ids", ids("The lasting number of each point")),
        ("faces", array(ids("Four positions in points"), "Faces, counter-clockwise seen from outside")),
        ("face_ids", ids("The lasting number of each face")),
        ("next_id", integer("The next unused number")),
        ("mirror", optional(array(plane, "The mirrors kept"))),
        ("split_from", optional(pairs("Each face a loop made, with the face it was cut from"))),
    ]);
    cage["description"] = "A whole cage, as part.feature answers one".into();
    cage
}

/// The `form` verb's parameters.
pub fn form_params() -> Vec<(&'static str, Value)> {
    let from_box = object(&[
        ("size", three("Size along x, y and z, mm")),
        ("faces", optional(ids("Cage faces along x, y and z; one each when left out"))),
    ]);
    let ring = object(&[
        ("diameter", number("Diameter through the middle of the section, mm")),
        ("width", number("Width of the section, mm")),
        ("height", number("Height of the section, mm")),
        ("around", integer("Steps around the ring, 3 or more")),
        ("faces", optional(ids("Cage faces across the width and the height; one each when left out"))),
    ]);
    vec![
        ("box", optional(from_box)),
        ("ring", optional(ring)),
        ("cage", optional(cage_param())),
        ("mirror", optional(array(mirror_axis("Axis"), "Keep the two sides matching across these planes"))),
    ]
}

/// The `edit_form` verb's parameters.
pub fn edit_form_params() -> Vec<(&'static str, Value)> {
    let change = object(&[
        (
            "action",
            one_of(
                &["move", "turn", "scale", "place", "pull_out", "add_loop", "mirror", "resize"],
                "move: by. turn: axis, degrees, about. scale: factors, about. place: one point, to. pull_out: faces, \
                 distance or by. add_loop: one edge, at. mirror: mirror, on. resize: size",
            ),
        ),
        ("points", optional(ids("Cage points by number"))),
        ("edges", optional(pairs("Cage edges, each by its two points"))),
        ("faces", optional(ids("Cage faces by number"))),
        ("by", optional(three("Distance moved along x, y and z, mm"))),
        ("to", optional(three("Position, mm"))),
        ("distance", optional(number("Distance along the faces' own direction, mm; negative goes in"))),
        ("axis", optional(three("Direction of the line turned about"))),
        ("degrees", optional(number("Angle, degrees"))),
        ("about", optional(three("Point that stays; the middle of what is chosen when left out"))),
        ("factors", optional(three("Scale along x, y and z"))),
        ("at", optional(number("Where the loop crosses its edge, 0 to 1; half way when left out"))),
        ("mirror", optional(mirror_axis("Mirror"))),
        ("on", optional(boolean("Whether to keep the mirror"))),
        (
            "size",
            optional(array(json!({"type": ["number", "null"]}), "Overall size along x, y and z, mm; null keeps one")),
        ),
    ]);
    vec![
        ("feature", string("The freeform shape's tree name, such as Form1")),
        ("cage", optional(cage_param())),
        ("changes", optional(array(change, "Changes made in order"))),
    ]
}
