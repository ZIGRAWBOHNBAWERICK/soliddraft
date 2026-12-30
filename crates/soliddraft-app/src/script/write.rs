//! Writes a part, or what was added to it, as a script.
//!
//! Each feature is written as the command a person would use, and run on a copy of the part
//! as the features before it left it. When that does not make the same feature, the feature
//! is written with `draw` or `add`, which hold its whole definition. So what is written
//! makes the same part, and picks are named as the script will find them.

use serde_json::{Map, Value, json};
use soliddraft_kernel_api::{FaceId, HoleDepth, HoleHead, HoleTip};
use soliddraft_model::thread::EXTERNAL_CLASSES;
use soliddraft_model::values::Input;
use soliddraft_model::{self as model, PatternSpec, PlaneRef, PullRef};
use soliddraft_script::edit::{PROGRAM, written};

use super::back::STOPPED;
use super::definition::{add_input, draw_input, face_name, plane_name, same};
use super::host::{edges, plainly};
use crate::command_tools::{CombineLine, Line, Run, broken, edge_by_name, name_of_edge, name_of_face, name_of_piece};
use crate::document::{Document, EndKind, FeatureId, FeatureKind, app_id, model_id};
use crate::sketch::{EntityKind, P2, Sketch};

/// A command and what it is given.
pub(super) type Asked = (&'static str, Value);

/// Writes commands and runs each on its copy of the part.
pub(super) struct Writer {
    pub doc: Document,
    run: Run,
    /// The statements, in order.
    pub statements: Vec<String>,
}

/// An edge as a saved reference knows it: by the two faces it lies between and, where they
/// meet in several, the faces at its ends. A question about what else it is, such as every
/// upright edge of a feature, could find edges the part does not mean once the part changes.
fn edge_question(doc: &Document, name: &str) -> Option<Value> {
    let edge = edge_by_name(doc, name)?;
    let (own, ends) = doc.model().edge_faces(edge)?;
    let names = |faces: &[FaceId]| faces.iter().map(|face| name_of_face(doc, *face)).collect::<Option<Vec<_>>>();
    let mut question = json!({ "between": names(&own)? });
    let alone = |question: &Value| edges(doc, question).is_ok_and(|found| found == [name]);
    if !alone(&question) {
        question["ends_at"] = json!(names(&ends)?);
    }
    alone(&question).then(|| json!({ PROGRAM: format!("part.edge({})", written(&question, 0)) }))
}

/// Picked edges, one or a list of them, as the questions that find them.
pub(super) fn shown_edges(doc: &Document, picks: &Value) -> Value {
    match picks {
        Value::Array(picks) => picks.iter().map(|pick| shown_edges(doc, pick)).collect(),
        Value::String(name) => edge_question(doc, name).unwrap_or_else(|| picks.clone()),
        other => other.clone(),
    }
}

/// The inputs that name picked edges.
pub(super) const PICKS: [&str; 2] = ["edge", "edges"];

/// A command as a statement.
pub(super) fn statement(doc: &Document, op: &str, input: &Value) -> String {
    let mut shown = input.clone();
    for key in PICKS {
        if let Some(picks) = shown.get_mut(key) {
            *picks = shown_edges(doc, picks);
        }
    }
    let empty = shown.as_object().is_none_or(Map::is_empty);
    format!("part.{op}({});", if empty { String::new() } else { written(&shown, 0) })
}

/// The line that runs a command.
pub(super) fn line(op: &str, input: &Value) -> Result<Line, String> {
    let mut input = input.clone();
    input["op"] = json!(op);
    serde_json::from_value(input).map_err(|e| e.to_string())
}

fn round(value: f64) -> f64 {
    (value * 1e9).round() / 1e9 + 0.0
}

/// A point in its plane's own coordinates.
fn own(p: P2) -> Value {
    json!([round(p.u), round(p.v)])
}

/// A sketch of plain circles and rectangles as `sketch` takes it.
fn shapes(sketch: &Sketch) -> Option<Value> {
    let drawn: Vec<&EntityKind> = sketch.entities.iter().filter(|e| !e.construction).map(|e| &e.kind).collect();
    let (mut shapes, mut rest) = (Vec::new(), drawn.as_slice());
    while let Some((first, others)) = rest.split_first() {
        rest = others;
        match first {
            EntityKind::Circle { center, radius } => {
                shapes.push(json!({ "shape": "circle", "center": own(*center), "diameter": round(radius * 2.0) }));
            }
            EntityKind::Line { a, .. } => {
                let [EntityKind::Line { b, .. }, EntityKind::Line { .. }, EntityKind::Line { .. }, ..] = rest else {
                    return None;
                };
                let size = *b - *a;
                shapes.push(json!({
                    "shape": "rectangle", "center": own(a.mid(*b)),
                    "width": round(size.u.abs()), "height": round(size.v.abs()),
                }));
                rest = &rest[3..];
            }
            _ => return None,
        }
    }
    (!shapes.is_empty()).then(|| Value::from(shapes))
}

fn vector(v: soliddraft_kernel_api::Vec3) -> Value {
    json!([v.x, v.y, v.z])
}

fn plane_ref(doc: &Document, plane: &PlaneRef) -> Option<String> {
    let plane = match plane {
        PlaneRef::Feature { feature } => model::SketchPlane::Feature { feature: *feature, offset: 0.0 },
        PlaneRef::Datum { datum, offset } => model::SketchPlane::Datum { datum: *datum, offset: *offset },
        PlaneRef::Face { face } => model::SketchPlane::Face { face: face.clone() },
    };
    plane_name(doc, &plane).filter(|(_, offset)| *offset == 0.0).map(|(name, _)| name)
}

/// The names of the edges saved references find.
fn edge_names(doc: &Document, edges: &[model::EdgeRef]) -> Option<Value> {
    let bodies = doc.model().live_bodies();
    // One reference stands for several edges where loops have cut a freeform face since.
    let mut names = Vec::new();
    for edge in edges {
        let found = bodies.iter().find_map(|(_, body)| doc.model().resolve_picked_edges(edge, *body).ok())?;
        for edge in found {
            names.push(name_of_edge(doc, edge)?);
        }
    }
    Some(Value::from(names))
}

/// The command a person would make this feature with, on a part as the features before it
/// leave it. It may leave out what the command can't say, so the caller compares.
pub(super) fn command_for(doc: &Document, kind: &FeatureKind, body: u32, merge: bool) -> Option<Asked> {
    let name = |id: FeatureId| doc.feature(id).map(|f| f.name.clone());
    let mut input = Map::new();
    let mut set = |key: &str, value: Value| {
        input.insert(key.to_owned(), value);
    };
    let op = match kind {
        FeatureKind::Sketch(s) => {
            let model::FeatureKind::Sketch(saved) = kind.to_model() else { return None };
            let (plane, offset) = plane_name(doc, &saved.plane)?;
            set("shapes", shapes(&s.sketch)?);
            set("plane", json!(plane));
            if offset != 0.0 {
                set("offset", json!(offset));
            }
            "sketch"
        }
        FeatureKind::ReferencePlane(plane) => {
            let (plane, offset) = plane_name(doc, plane)?;
            set("plane", json!(plane));
            set("offset", json!(offset));
            "reference_plane"
        }
        FeatureKind::Extrude(p) => {
            set("sketch", json!(name(p.sketch?)?));
            set("depth", json!(p.depth));
            set("flip", json!(p.flip));
            ends(doc, &p.end, &mut set)?;
            if let Some(taper) = p.choices.taper {
                set("taper", json!(taper));
            }
            if !merge {
                set("merge", json!(false));
            }
            "extrude"
        }
        FeatureKind::Cut(p) => {
            set("sketch", json!(name(p.sketch)?));
            set("through_all", json!(p.through_all));
            set("depth", json!(p.depth));
            set("flip", json!(p.flip));
            if let Some(end) = &p.up_to {
                ends(doc, end, &mut set)?;
            }
            if let Some(taper) = p.choices.taper {
                set("taper", json!(taper));
            }
            "cut"
        }
        FeatureKind::Revolve(r) => {
            set("sketch", json!(name(app_id(r.sketch))?));
            set("axis_origin", json!(r.axis_origin));
            set("axis_direction", json!(r.axis_direction));
            set("angle_deg", json!(r.angle_deg));
            if !r.operation.is_boss() {
                set("cut", json!(true));
            } else if !merge {
                set("merge", json!(false));
            }
            "revolve"
        }
        FeatureKind::Combine { operation, tool } => {
            set("body", json!(doc.plain_body_name(body)));
            set("with", json!(doc.plain_body_name(*tool)));
            set("operation", serde_json::to_value(CombineLine::of(*operation)).ok()?);
            "combine"
        }
        FeatureKind::Thread(t) => {
            // A thread that is no metric one has its own words, which the command can't say.
            if t.thread.designation_override.is_some() {
                return None;
            }
            set("edge", edge_names(doc, std::slice::from_ref(&*t.edge))?[0].clone());
            set("size", json!(t.thread.size));
            if !t.thread.is_coarse() {
                set("pitch", json!(t.thread.pitch));
            }
            if t.thread.class != EXTERNAL_CLASSES[0] {
                set("class", json!(t.thread.class));
            }
            if let Some(length) = t.thread.length {
                set("length", json!(length));
            }
            "thread"
        }
        FeatureKind::Parting(p) => {
            let (plane, _) = plane_name(doc, &p.plane)?;
            return Some(("parting_plane", crate::plastic::tools::parting_line(p, &plane)));
        }
        FeatureKind::Plastic(part) => {
            let face = match part.face() {
                Some(face) => Some(face_name(doc, face)?),
                None => None,
            };
            return Some((part.kind().command(), crate::plastic::tools::line(part, face.as_deref())));
        }
        FeatureKind::Fillet(p) => {
            set("edges", edge_names(doc, &p.edges)?);
            set("radius", json!(p.radius));
            "fillet"
        }
        FeatureKind::Chamfer(p) => {
            set("edges", edge_names(doc, &p.edges)?);
            set("distance", json!(p.distance));
            if let Some(other) = p.other_distance {
                set("other_distance", json!(other));
            }
            "chamfer"
        }
        FeatureKind::Hole(h) => {
            let face = face_name(doc, &h.face)?;
            set("face", json!(face));
            set("points", h.points.iter().map(|p| own(*p)).collect());
            set("diameter", json!(h.diameter));
            if let HoleDepth::Blind { depth } = h.depth {
                set("depth", json!(depth));
            }
            if let HoleTip::Cone { angle_deg } = h.tip {
                set("tip_angle", json!(angle_deg));
            }
            match h.head {
                Some(HoleHead::Counterbore { diameter, depth }) => {
                    set("counterbore", json!({ "diameter": diameter, "depth": depth }));
                }
                Some(HoleHead::Countersink { diameter, angle_deg }) => {
                    set("countersink", json!({ "diameter": diameter, "angle": angle_deg }));
                }
                None => {}
            }
            if h.thread.is_some() {
                return None;
            }
            "hole"
        }
        FeatureKind::Pattern(p) => {
            if let Some(source) = p.source {
                set("source", json!(name(app_id(source))?));
            }
            match p.layout {
                PatternSpec::Linear { direction, spacing, count, second } => {
                    set("direction", vector(direction));
                    set("spacing", json!(spacing));
                    set("count", json!(count));
                    if let Some(row) = second {
                        set("second_direction", vector(row.direction));
                        set("second_spacing", json!(row.spacing));
                        set("second_count", json!(row.count));
                    }
                    if !p.skipped.is_empty() {
                        set("skip", json!(p.skipped));
                    }
                    "linear_pattern"
                }
                PatternSpec::Circular { axis_origin, axis_direction, count, angle } => {
                    set("axis_origin", vector(axis_origin));
                    set("axis_direction", vector(axis_direction));
                    set("count", json!(count));
                    set("angle", json!(angle));
                    "circular_pattern"
                }
            }
        }
        FeatureKind::Mirror(m) => {
            set("plane", json!(plane_ref(doc, &m.plane)?));
            set("keep_original", json!(m.keep_original || !m.sources.is_empty()));
            if !m.sources.is_empty() {
                let features = m.sources.iter().map(|id| name(app_id(*id))).collect::<Option<Vec<_>>>()?;
                set("features", json!(features));
            }
            "mirror"
        }
        FeatureKind::Shell(s) => {
            let mut faces = Vec::new();
            for face in s.open_faces.picked() {
                let bodies = doc.model().live_bodies();
                let found = bodies.iter().find_map(|(_, body)| doc.model().resolve_picked_faces(face, *body).ok());
                match found.as_deref() {
                    Some([_, _, ..]) => {
                        for piece in found.into_iter().flatten() {
                            faces.push(name_of_piece(doc, piece)?);
                        }
                    }
                    _ => faces.push(face_name(doc, face)?),
                }
            }
            set("open_faces", json!(faces));
            if s.open_faces.is_all() {
                set("all_faces", json!(true));
            }
            set("thickness", serde_json::to_value(&s.thickness).ok()?);
            "shell"
        }
        FeatureKind::Draft(d) => {
            let faces = d.faces.iter().map(|f| face_name(doc, f)).collect::<Option<Vec<_>>>()?;
            set("faces", json!(faces));
            set("neutral", json!(plane_ref(doc, &d.neutral)?));
            match &d.pull {
                Some(PullRef::Axis { axis }) => set("pull", serde_json::to_value(axis).ok()?),
                Some(_) => return None,
                None => {}
            }
            set("angle", json!(d.angle));
            set("reverse", json!(d.reverse));
            "draft"
        }
        FeatureKind::Offset(o) => {
            set("distance", json!(o.distance));
            "offset"
        }
        FeatureKind::Form(f) => {
            set("cage", serde_json::to_value(&f.cage).ok()?);
            "form"
        }
        _ => return None,
    };
    Some((op, Value::Object(input)))
}

fn ends(doc: &Document, end: &EndKind, set: &mut impl FnMut(&str, Value)) -> Option<()> {
    match end {
        EndKind::Blind => {}
        EndKind::UpToNext => set("up_to_next", json!(true)),
        EndKind::UpToFace(Some(face)) => set("up_to_face", json!(face_name(doc, face)?)),
        _ => return None,
    }
    Some(())
}

/// The command that holds the feature's whole definition.
pub(super) fn whole_for(doc: &Document, kind: &model::FeatureKind, body: u32) -> Result<Asked, String> {
    if let model::FeatureKind::Sketch(sketch) = kind
        && let Ok(input) = draw_input(doc, sketch)
    {
        return Ok(("draw", input));
    }
    add_input(doc, kind, body).map(|input| ("add", input))
}

/// The material of the part or of one body, as `set_material` takes it.
pub(super) fn material(doc: &Document, assigned: &model::MaterialAssignment) -> Value {
    let id = &assigned.material;
    let copy = doc.model().materials().snapshots.materials.iter().find(|m| m.id == *id);
    let library = crate::settings::material_catalog();
    let mut input = json!({ "material": copy.map_or(id.0.as_str(), |m| m.name.as_str()) });
    if library.materials().all(|(_, m)| m.id != *id)
        && let Some(density) = copy.and_then(|m| m.density_kg_m3)
    {
        input["density_kg_m3"] = json!(density);
    }
    if let Some(body) = assigned.body {
        input["body"] = json!(doc.plain_body_name(body));
    }
    input
}

/// How `drive` names an input of a feature called `name`.
pub(super) fn drive(doc: &Document, input: &Input, expression: &str) -> Option<Value> {
    let feature = doc.model().feature(input.feature())?;
    Some(match input {
        Input::Dimension { constraint, .. } => {
            let model::FeatureKind::Sketch(s) = &feature.kind else { return None };
            let number = s.sketch.constraints.iter().filter(|c| c.is_dimension()).position(|c| c.id == *constraint)?;
            json!({ "sketch": feature.name, "dimension": number + 1, "expression": expression })
        }
        Input::Depth { .. } => json!({ "feature": feature.name, "parameter": "depth", "expression": expression }),
        Input::Parameter { parameter, .. } => {
            json!({ "feature": feature.name, "parameter": parameter.key(), "expression": expression })
        }
    })
}

impl Writer {
    /// Writes on from `doc`, a copy of the part.
    pub fn new(doc: Document) -> Self {
        Self { run: Run::after(&doc), doc, statements: Vec::new() }
    }

    /// Runs a command and writes it. The copy stays as it was when it fails or when `keep`
    /// says no to what it made.
    pub fn call(
        &mut self,
        op: &str,
        input: &Value,
        keep: impl Fn(&Document, &[FeatureId]) -> bool,
    ) -> Result<(), String> {
        let text = statement(&self.doc, op, input);
        let command = line(op, input)?;
        let (run, depth, ids) = (self.run.clone(), self.doc.undo_depth(), self.doc.model().ids_given());
        let ran = command.run(&mut self.doc, &mut self.run);
        if ran.is_err() || !keep(&self.doc, &self.run.made[run.made.len()..]) {
            self.run = run;
            self.doc.abandon(depth)?;
            self.doc.rewind_ids(ids);
            return Err(ran.err().unwrap_or_else(|| "the command makes something else".into()));
        }
        self.statements.push(text);
        Ok(())
    }

    /// A command that must work.
    pub fn plainly(&mut self, op: &str, input: &Value) -> Result<(), String> {
        self.call(op, input, |_, _| true).map_err(|error| plainly(&error))
    }

    /// Writes feature `id` of `part`, with its name, its suppression and what drives it.
    pub fn feature(&mut self, part: &Document, id: FeatureId) -> Result<(), String> {
        let (feature, saved) = part.feature(id).zip(part.model().feature(model_id(id))).ok_or("no such feature")?;
        let name = &feature.name;
        if matches!(saved.kind, model::FeatureKind::ImportStep(_) | model::FeatureKind::Scan(_)) {
            return Err(format!("{name} comes from an imported file, which a script can't hold."));
        }
        if broken(feature) {
            return Err(format!("{name} does not build. Repair it first."));
        }
        let kind = FeatureKind::from_model(&saved.kind);
        // One that does not join the body its sketch is in starts its own.
        let sketch = kind.sketch().and_then(|id| part.model().feature(model_id(id)));
        let merge = sketch.is_none_or(|sketch| sketch.body == saved.body);
        let ways = [
            command_for(&self.doc, &kind, saved.body, merge),
            whole_for(&self.doc, &saved.kind, saved.body).ok(),
            add_input(&self.doc, &saved.kind, saved.body).ok().map(|input| ("add", input)),
        ];
        let is_it = |doc: &Document, made: &[FeatureId]| {
            let made = made.last().and_then(|made| doc.model().feature(model_id(*made)));
            made.is_some_and(|made| {
                same(&model::Feature { name: name.clone(), suppressed: feature.suppressed, ..made.clone() }, saved)
            })
        };
        let mut why = String::new();
        let wrote = ways.into_iter().flatten().any(|(op, input)| {
            self.doc.plan_ids(vec![model_id(id)]);
            self.call(op, &input, is_it).map_err(|error| why = error).is_ok()
        });
        if !wrote {
            log::info!("{name} can't be written: {why}");
            return Err(format!("{name} can't be written in a script yet."));
        }
        let made = self.doc.feature(id).map(|f| f.name.clone()).unwrap_or_default();
        if made != *name {
            self.plainly("rename", &json!({ "feature": made, "name": name }))?;
        }
        if feature.suppressed {
            self.plainly("suppress", &json!({ "feature": name, "suppressed": true }))?;
        }
        Ok(())
    }
}

/// The whole part as a script. Running it makes the same features with the same names and
/// values.
pub(super) fn part(doc: &Document, stopped: &dyn Fn() -> bool) -> Result<String, String> {
    let saved = doc.model();
    if doc.features.is_empty() {
        return Err("The part has no features to save as a script.".into());
    }
    if !saved.contents().configurations.is_empty() {
        return Err("This part has configurations, which a script can't hold yet.".into());
    }
    let mut copy = doc.scratch();
    copy.start_fresh(Vec::new());
    let mut writer = Writer::new(copy);
    let mut sizes = String::new();
    let mut waiting: Vec<(&str, &str)> = Vec::new();
    for (name, expression) in saved.values().globals() {
        match expression.trim().parse::<f64>() {
            Ok(number) if number.is_finite() => {
                writer.plainly("set_value", &json!({ "name": name, "expression": expression }))?;
                sizes += &format!("size({}, {});\n", json!(name), soliddraft_script::edit::number(number));
            }
            _ => waiting.push((name, expression)),
        }
    }
    writer.statements.clear();
    let mut drivers: Vec<(&Input, &str)> = saved.values().drivers().collect();
    let ids: Vec<Option<FeatureId>> = std::iter::once(None).chain(doc.features.iter().map(|f| Some(f.id))).collect();
    for id in ids {
        if stopped() {
            return Err(STOPPED.into());
        }
        if let Some(id) = id {
            writer.feature(doc, id)?;
        }
        // A formula and what it drives go in as soon as what they read is there.
        loop {
            let before = waiting.len() + drivers.len();
            waiting.retain(|(name, expression)| {
                writer.call("set_value", &json!({ "name": name, "expression": expression }), |_, _| true).is_err()
            });
            drivers.retain(|(input, expression)| match drive(&writer.doc, input, expression) {
                Some(asked) => writer.call("drive", &asked, |_, _| true).is_err(),
                None => true,
            });
            if waiting.len() + drivers.len() == before {
                break;
            }
        }
    }
    if let Some((name, _)) = waiting.first() {
        return Err(format!("The value {name} can't be written in a script yet."));
    }
    if !drivers.is_empty() {
        return Err("A formula of this part can't be written in a script yet.".into());
    }
    for assigned in &saved.materials().material {
        writer.plainly("set_material", &material(doc, assigned))?;
    }
    let lines = writer.statements.join("\n");
    Ok(format!("version(1);\n{sizes}\npart.start_over();\n{lines}\n"))
}
