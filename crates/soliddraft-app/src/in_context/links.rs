//! Sketch curves linked to other components, the assembly's planes and axes, and what the
//! user sees of every in-context reference: which part it follows, the mates that can move
//! that part, and Delink.
//!
//! The curves are read from the other part's exact body, where the assembly's design
//! places it, and kept in the part ([`soliddraft_model::sketch::LinkContext`]).

use egui::Pos2;
use soliddraft_assembly::SolverState;
use soliddraft_drawing::Rigid;
use soliddraft_kernel_api::drawing::{Curve3, CurveSource};
use soliddraft_model::query::FaceQuery;
use soliddraft_model::sketch::{LinkContext, ModelLink, ModelLinkKind};
use soliddraft_model::{DatumAxis, EdgeRef};

use super::*;
use crate::state::Tool;

/// How near a click must come to an edge to take it, in points.
const EDGE_REACH: f32 = 7.0;

/// How finely, in millimetres, an edge is sampled to tell which one a drawn edge shows.
const EDGE_CHORD: f64 = 0.01;

fn rigid(p: &soliddraft_assembly::Placement) -> Rigid {
    Rigid { rotation: p.rotation.to_array(), translation: Vec3::new(p.translation.x, p.translation.y, p.translation.z) }
}

/// An edge or an outline of another part to link to, or an axis of the assembly.
struct Source {
    kind: ModelLinkKind,
    /// Its persistent name; empty when it has only a query.
    name: String,
    /// The query that finds it by what it is.
    find: Option<serde_json::Value>,
    label: String,
}

/// Refuses a reference from the part at `own` to `other` when `other` already depends on
/// that part, through its own in-context references or those of the parts they name, and
/// says which parts form the loop.
pub(super) fn refuse_loop(
    doc: &mut AssemblyDocument,
    kernel: &Arc<dyn Kernel>,
    own: &PlacedOccurrence,
    other: &PlacedOccurrence,
) -> Result<(), String> {
    let me = own.document().to_string();
    let part = &own.definition_label;
    let mut seen: Vec<String> = Vec::new();
    let mut open = vec![(other.document().to_string(), Some(other.definition), vec![other.definition_label.clone()])];
    while let Some((id, definition, chain)) = open.pop() {
        if id == me {
            let ring = format!("{part} → {}", chain.join(" → "));
            let way_out = match &chain[..] {
                [.., last, _] => format!("Delink {part} in {last}, or follow a different part."),
                _ => "It is another copy of this part; follow a different one.".to_owned(),
            };
            return Err(format!("{part} would depend on itself: {ring}. {way_out}"));
        }
        // A part this assembly does not hold cannot be read from here.
        let Some(definition) = definition.filter(|_| !seen.contains(&id)) else { continue };
        seen.push(id);
        let name = chain.last().cloned().unwrap_or_default();
        let read = doc.exact(definition, &KernelSource::new(kernel.clone()));
        let read = read.map_err(|why| format!("{name} could not be read: {why}"))?;
        let read = read.lock().map_err(|_| format!("{name} is busy"))?;
        for (_, r) in soliddraft_model::context::all(read.features()) {
            let here = r.assembly == doc.id().to_string();
            let named = doc.placed_occurrences().into_iter().filter(|o| !o.is_assembly()).find(|o| {
                if r.document.is_empty() {
                    here && o.path.to_string() == r.component
                } else {
                    o.document().to_string() == r.document
                }
            });
            let (id, definition, name) = match named {
                Some(o) => (o.document().to_string(), Some(o.definition), o.definition_label),
                None if r.document.is_empty() => continue,
                None => (r.document.to_owned(), None, r.component_name.to_owned()),
            };
            open.push((id, definition, chain.iter().cloned().chain([name]).collect()));
        }
    }
    Ok(())
}

/// `link` read afresh from the open assembly: its curves, in the part's frame, and the
/// names its source has now. `normal` is the sketch's, along which an outline is seen.
pub(super) fn read(
    doc: &mut AssemblyDocument,
    kernel: &Arc<dyn Kernel>,
    link: &ModelLink,
    normal: Option<Vec3>,
) -> Result<ModelLink, String> {
    let c = link.context.as_deref().ok_or("it is not an in-context reference")?;
    let (own, other) = ends(doc, kernel, &c.own, (&c.component, &c.component_name), &c.document)?;
    let name = link.reference.as_str().unwrap_or_default();
    let assembly_name = doc.assembly().name.clone();
    let mut now = c.clone();
    now.broken = None;
    now.assembly_name.clone_from(&assembly_name);
    let mut out = link.clone();
    let Some(other) = other else {
        let datum = AssemblyDatum::read(name).ok_or("the assembly has no such geometry")?;
        let place = rigid(&own.placement.inverse());
        now.curves = datum.curve().iter().map(|c| place.curve(c)).collect();
        now.points = datum.point().iter().map(|p| place.apply(*p)).collect();
        out.label = format!("{assembly_name} · {}", datum.label());
        now.component_name = assembly_name;
        out.context = Some(Box::new(now));
        return Ok(out);
    };
    let into_own = other.placement_in(&own.placement);
    let part = doc.exact(other.definition, &KernelSource::new(kernel.clone()))?;
    let part = part.lock().map_err(|_| format!("{} is busy", other.label))?;
    let (curves, name, label) = match link.kind {
        ModelLinkKind::Edge => edge_curves(&part, name, c.find.as_ref())?,
        ModelLinkKind::Silhouette => {
            let n = normal.ok_or("the sketch has no plane")?;
            let n = into_own.inverse().rotate(DVec3::new(n.x, n.y, n.z));
            outline(&part, name, c.find.as_ref(), Vec3::new(n.x, n.y, n.z))?
        }
        ModelLinkKind::Datum => return Err("a part has no such geometry".into()),
    };
    let place = rigid(&into_own);
    now.curves = curves.iter().map(|c| place.curve(c)).collect();
    now.component_name.clone_from(&other.label);
    out.reference = name.into();
    out.label = format!("{} · {label}", other.label);
    out.context = Some(Box::new(now));
    Ok(out)
}

/// A source's curves in its part's frame, with its name and label now.
type Curves = (Vec<Curve3>, String, String);

/// The edge named `name` or found by `find`.
fn edge_curves(
    part: &soliddraft_model::Document,
    name: &str,
    find: Option<&serde_json::Value>,
) -> Result<Curves, String> {
    let mut why = "the edge is gone".to_owned();
    let read = |body, edge| part.kernel().edge_curve(body, edge).map_err(|_| "the edge could not be read".to_owned());
    if let Ok(r) = serde_json::from_str::<EdgeRef>(name) {
        for (_, body) in part.live_bodies() {
            match part.resolve_edge(&r, body) {
                Ok(edge) => return Ok((vec![read(body, edge)?], name.to_owned(), r.label.to_string())),
                Err(e) => why = e.message,
            }
        }
    }
    let find = find.and_then(|f| serde_json::from_value::<[FaceQuery; 2]>(f.clone()).ok());
    if let Some(edge) = find.and_then(|find| part.find_edge_between(&find))
        && let Some(body) = holding(part, |t| t.edge(edge).is_some())
    {
        let named = part.edge_ref(edge).ok();
        let label = named.as_ref().map_or_else(|| "Edge".to_owned(), |r| r.label.to_string());
        let name = named.and_then(|r| serde_json::to_string(&r).ok()).unwrap_or_default();
        return Ok((vec![read(body, edge)?], name, label));
    }
    Err(why)
}

/// The outline, seen along `normal`, of the face named `name` or found by `find`.
fn outline(
    part: &soliddraft_model::Document,
    name: &str,
    find: Option<&serde_json::Value>,
    normal: Vec3,
) -> Result<Curves, String> {
    let find = find.and_then(|f| serde_json::from_value::<FaceQuery>(f.clone()).ok());
    let (body, faces, renamed) = find_face(part, name, find.as_ref(), PIECES)?;
    let seen = part.kernel().silhouette_curves(body, normal);
    let seen = seen.map_err(|_| "its outline could not be found from this side".to_owned())?;
    let curves: Vec<Curve3> = seen
        .into_iter()
        .filter(|c| matches!(c.source, CurveSource::Silhouette(f) if faces.contains(&f)))
        .map(|c| c.curve)
        .collect();
    if curves.is_empty() {
        return Err("the face has no outline seen along the sketch's normal".into());
    }
    let (name, label) = renamed.unwrap_or_else(|| (name.to_owned(), face_label(name)));
    Ok((curves, name, label))
}

/// `link` marked broken for `why`, its curves kept.
pub(super) fn broken(link: &ModelLink, why: String) -> ModelLink {
    let mut out = link.clone();
    if let Some(c) = out.context.as_mut() {
        c.broken = Some(why);
    }
    out
}

/// Whether two readings of a link say the same.
pub(super) fn same(a: &ModelLink, b: &ModelLink) -> bool {
    let (Some(p), Some(q)) = (a.context.as_deref(), b.context.as_deref()) else { return a == b };
    a.reference == b.reference
        && a.label == b.label
        && p.broken == q.broken
        && p.assembly_name == q.assembly_name
        && p.component_name == q.component_name
        && matches!(
            (serde_json::to_value((&p.curves, &p.points)), serde_json::to_value((&q.curves, &q.points))),
            (Ok(a), Ok(b)) if close(&a, &b)
        )
}

/// Whether two values hold the same, their numbers within [`SAME_PLANE`].
fn close(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    use serde_json::Value;
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => {
            matches!((a.as_f64(), b.as_f64()), (Some(a), Some(b)) if (a - b).abs() <= SAME_PLANE)
        }
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| close(a, b)),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(key, a)| b.get(key).is_some_and(|b| close(a, b)))
        }
        _ => a == b,
    }
}

/// Takes a click of Convert entities or Silhouette edges at `pos` that met nothing of the
/// part: links the open sketch to the edge, face or outline of the component under it.
/// Returns false when no component is there.
pub(super) fn click(state: &mut AppState, pos: Pos2) -> bool {
    let rect = state.viewport.rect;
    let tool = state.sketch.as_ref().map(|s| s.tool);
    let Some(context) = state.assembly.in_context.as_ref().and_then(|ic| ic.context.as_ref()) else { return false };
    let camera = &state.viewport.camera;
    // An edge takes the click before the faces beside it, as on the part itself.
    let edge = if tool == Some(Tool::Convert) { edge_under(context, camera, rect, pos) } else { None };
    let (origin, dir) = camera.ray(pos, rect);
    let result = match (edge, pick(context, origin, dir)) {
        (Some((path, at)), _) => edge_source(state, &path, at).and_then(|found| link(state, &path, vec![found])),
        (None, Some(met)) => face_sources(state, &met, tool).and_then(|found| link(state, &met.path, found)),
        (None, None) => return false,
    };
    if let (Err(why), Some(sketch)) = (result, state.sketch.as_mut()) {
        sketch.say(why);
    }
    true
}

/// The drawn edge of another component nearest `pos` on screen, within [`EDGE_REACH`] and
/// with no face in front of it: the component, and the point of the edge in the part's
/// frame.
fn edge_under(
    context: &ContextMesh,
    camera: &crate::viewport::camera::Camera,
    rect: egui::Rect,
    pos: Pos2,
) -> Option<(OccurrencePath, glam::Vec3)> {
    let mut near: Vec<(f32, usize, glam::Vec3)> = Vec::new();
    for (i, line) in context.mesh.edges.iter().enumerate() {
        for pair in line.windows(2) {
            let (a, b) = (glam::Vec3::from_array(pair[0]), glam::Vec3::from_array(pair[1]));
            let (Some(p), Some(q)) = (camera.project(a, rect), camera.project(b, rect)) else { continue };
            let along = q - p;
            let t = if along.length_sq() > 0.0 { (pos - p).dot(along) / along.length_sq() } else { 0.0 };
            let t = t.clamp(0.0, 1.0);
            let off = pos.distance(p + along * t);
            if off <= EDGE_REACH {
                near.push((off, i, a.lerp(b, t)));
            }
        }
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.into_iter().find_map(|(_, i, at)| {
        let (origin, dir) = camera.ray(camera.project(at, rect)?, rect);
        let far = (at - origin).dot(dir) / dir.length_squared();
        // The faces the edge bounds lie at its own depth, to the display mesh's rounding.
        let hidden = hit(&context.mesh, origin, dir).is_some_and(|(d, _)| d < far * (1.0 - 1e-3));
        (!hidden).then(|| context.edge_owners.get(i).map(|(path, _)| (path.clone(), at)))?
    })
}

/// The other component at `path` with its exact part and its place in the part's frame.
type Other = (Arc<std::sync::Mutex<soliddraft_model::Document>>, soliddraft_assembly::Placement);

fn other_part(state: &mut AppState, path: &OccurrencePath) -> Result<Other, String> {
    let kernel = state.doc.kernel().clone();
    let ic = state.assembly.in_context.as_ref().ok_or("No part is edited in context.")?;
    let s = state.assembly.session.as_mut().ok_or("Open an assembly first.")?;
    let gone = "The component is no longer in the assembly.";
    let own = s.doc.placed_occurrence(&ic.path).ok_or(gone)?;
    let other = s.doc.placed_occurrence(path).ok_or(gone)?;
    let into_own = other.placement_in(&own.placement);
    Ok((s.doc.exact(other.definition, &KernelSource::new(kernel))?, into_own))
}

/// An edge of a part as a source to link to. `None` when neither a name nor a query tells
/// it apart.
fn named_edge(part: &soliddraft_model::Document, edge: soliddraft_kernel_api::EdgeId) -> Option<Source> {
    let named = part.edge_ref(edge).ok();
    let find = part.query_of_edge(edge).and_then(|q| serde_json::to_value(q).ok());
    if named.is_none() && find.is_none() {
        return None;
    }
    let label = named.as_ref().map_or_else(|| "Edge".to_owned(), |r| r.label.to_string());
    let name = named.and_then(|r| serde_json::to_string(&r).ok()).unwrap_or_default();
    Some(Source { kind: ModelLinkKind::Edge, name, find, label })
}

const UNNAMED: &str = "That has no lasting name to follow";

/// The exact edge of the component at `path` that the point `at`, in the part's frame, was
/// drawn for: the one that passes nearest it.
fn edge_source(state: &mut AppState, path: &OccurrencePath, at: glam::Vec3) -> Result<Source, String> {
    let (part, into_own) = other_part(state, path)?;
    let part = part.lock().map_err(|_| "The component is busy".to_owned())?;
    let at = into_own.inverse().apply(at.as_dvec3());
    let at = Vec3::new(at.x, at.y, at.z);
    let mut best: Option<(f64, soliddraft_kernel_api::EdgeId)> = None;
    for (_, body) in part.live_bodies() {
        let topology = part.kernel().topology(body).map_err(|e| e.to_string())?;
        for edge in &topology.edges {
            // The box is never farther than the edge, so a farther box rules the edge out.
            let b = &edge.bbox;
            let out = |v: f64, lo: f64, hi: f64| (lo - v).max(v - hi).max(0.0);
            let gap = Vec3::new(out(at.x, b.min.x, b.max.x), out(at.y, b.min.y, b.max.y), out(at.z, b.min.z, b.max.z));
            if best.is_some_and(|(d, _)| gap.length() >= d) {
                continue;
            }
            let Ok(curve) = part.kernel().edge_curve(body, edge.id) else { continue };
            let points = curve.sample(EDGE_CHORD);
            let d = points.windows(2).map(|w| to_segment(at, w[0], w[1])).fold(f64::INFINITY, f64::min);
            if best.is_none_or(|(near, _)| d < near) {
                best = Some((d, edge.id));
            }
        }
    }
    best.and_then(|(_, edge)| named_edge(&part, edge)).ok_or_else(|| UNNAMED.to_owned())
}

/// The distance from `p` to the segment from `a` to `b`.
fn to_segment(p: Vec3, a: Vec3, b: Vec3) -> f64 {
    let along = b - a;
    let length = along.dot(along);
    let t = if length > 0.0 { ((p - a).dot(along) / length).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + along * t)
}

/// What a click on the face `met` stands for: its outline with Silhouette edges, else the
/// edges around it.
fn face_sources(state: &mut AppState, met: &ContextPick, tool: Option<Tool>) -> Result<Vec<Source>, String> {
    let (part, _) = other_part(state, &met.path)?;
    let part = part.lock().map_err(|_| format!("{} is busy", met.component))?;
    let (body, faces, _) = find_face(&part, &met.face, None, PIECES)?;
    let topology = part.kernel().topology(body).map_err(|e| e.to_string())?;
    if tool == Some(Tool::Silhouette) {
        if faces.iter().any(|f| topology.face(*f).is_some_and(|f| f.normal.is_some())) {
            return Err("A flat face has no outline of its own; Convert entities projects its edges".into());
        }
        let find = faces.first().and_then(|f| part.query_of_face(*f)).and_then(|q| serde_json::to_value(q).ok());
        let label = met.face_label.clone();
        return Ok(vec![Source { kind: ModelLinkKind::Silhouette, name: met.face.clone(), find, label }]);
    }
    let around: std::collections::BTreeSet<_> =
        faces.iter().filter_map(|f| topology.face(*f)).flat_map(|f| f.edges.iter().copied()).collect();
    let found: Vec<Source> = around
        .into_iter()
        .filter(|e| !crate::fillet_collect::smooth(part.kernel().as_ref(), body, &topology, *e))
        .filter_map(|edge| named_edge(&part, edge))
        .collect();
    if found.is_empty() { Err(UNNAMED.into()) } else { Ok(found) }
}

/// Projects `found` of the component at `path`, or of the assembly for the root's path,
/// onto the open sketch and links each to its source. The sketch edit is queued.
fn link(state: &mut AppState, path: &OccurrencePath, found: Vec<Source>) -> Result<(), String> {
    let kernel = state.doc.kernel().clone();
    let ic = state.assembly.in_context.as_ref().ok_or("No part is edited in context.")?;
    let s = state.assembly.session.as_mut().ok_or("Open an assembly first.")?;
    let sketch = state.sketch.as_mut().ok_or("Open a sketch first.")?;
    let document = s.doc.placed_occurrence(path).filter(|_| !path.is_root()).map(|o| o.document().to_string());
    let (mut added, mut refused, mut name) = (0, None, String::new());
    for source in found {
        let context = LinkContext {
            assembly: s.doc.id().to_string(),
            assembly_name: String::new(),
            own: ic.path.to_string(),
            component: path.to_string(),
            component_name: String::new(),
            document: document.clone().unwrap_or_default(),
            find: source.find,
            curves: Vec::new(),
            points: Vec::new(),
            broken: None,
        };
        let twin = |l: &ModelLink| {
            let same = |c: &LinkContext| c.assembly == context.assembly && c.component == context.component;
            l.kind == source.kind && l.reference == source.name.as_str() && l.context.as_deref().is_some_and(same)
        };
        if !source.name.is_empty() && sketch.sketch.links.iter().any(twin) {
            refused = Some("That is already projected onto this sketch".to_owned());
            continue;
        }
        let new = ModelLink {
            entities: Vec::new(),
            kind: source.kind,
            reference: source.name.into(),
            label: source.label,
            context: Some(Box::new(context)),
            missing: None,
        };
        let mut new = match read(&mut s.doc, &kernel, &new, Some(sketch.plane.normal)) {
            Ok(new) => new,
            Err(why) => {
                refused = Some(why);
                continue;
            }
        };
        let kept = new.context.as_deref().expect("just read");
        let kinds = soliddraft_model::project_context(kept, &sketch.plane);
        if kinds.is_empty() {
            refused = Some("It runs along the sketch's normal, so it projects to nothing".into());
            continue;
        }
        name.clone_from(&kept.component_name);
        let construction = new.kind == ModelLinkKind::Datum;
        new.entities = kinds.into_iter().map(|kind| sketch.sketch.add(kind, construction)).collect();
        sketch.sketch.links.push(new);
        added += 1;
    }
    if added == 0 {
        return Err(refused.unwrap_or_else(|| "Nothing to project".to_owned()));
    }
    soliddraft_model::sketch::solve::solve(&mut sketch.sketch, None, true);
    let mates = s.doc.mates_between(&ic.path, path);
    sketch.say(format!("Linked {added} curve{} to {name}{}", if added == 1 { "" } else { "s" }, may_move(&mates)));
    let edit = Command::EditSketch { id: sketch.feature, sketch: sketch.sketch.clone() };
    state.push(AppAction::Command(edit));
    Ok(())
}

/// " · Distance1 may move it", or nothing when no mate can.
pub(super) fn may_move(mates: &[String]) -> String {
    if mates.is_empty() { String::new() } else { format!(" · {} may move it", and_list(mates)) }
}

/// The names of the mates that can move the components at `from` against the part edited in
/// context, each once.
pub(super) fn mates_of(state: &AppState, from: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for g in groups(state, None).into_iter().filter(|g| from.contains(&g.component)) {
        for mate in g.mates.into_iter().flatten() {
            if !out.contains(&mate) {
                out.push(mate);
            }
        }
    }
    out
}

/// The bar's list of the assembly's own geometry: its planes to sketch on, or in a sketch
/// its axes and origin to link to. Returns what was chosen.
pub(super) fn datum_menu(ui: &mut egui::Ui, in_sketch: bool) -> Option<AssemblyDatum> {
    let (title, tip, items) = if in_sketch {
        let axes = [DatumAxis::X, DatumAxis::Y, DatumAxis::Z].map(AssemblyDatum::Axis);
        let items: Vec<_> = axes.into_iter().chain([AssemblyDatum::Origin]).collect();
        ("Assembly axes", "Project an axis or the origin of the assembly onto the sketch", items)
    } else {
        let planes = [DatumPlane::Front, DatumPlane::Top, DatumPlane::Right].map(AssemblyDatum::Plane);
        ("Assembly planes", "Sketch on a plane of the assembly", planes.to_vec())
    };
    let mut chosen = None;
    ui.menu_button(title, |ui| {
        for datum in items {
            if ui.button(format!("Assembly {}", lower_first(datum.label()))).clicked() {
                chosen = Some(datum);
                ui.close();
            }
        }
    })
    .response
    .on_hover_text(tip);
    chosen
}

/// "Top plane" as it reads inside a name; "X axis" stays.
fn lower_first(label: &str) -> String {
    if label.starts_with(['X', 'Y', 'Z']) { label.to_owned() } else { label.to_lowercase() }
}

/// Sketches on a plane of the assembly, or links the open sketch to an axis or the origin.
pub(super) fn use_datum(state: &mut AppState, datum: AssemblyDatum) {
    if let AssemblyDatum::Plane(plane) = datum {
        let name = state.assembly.session.as_ref().map(|s| s.doc.assembly().name.clone()).unwrap_or_default();
        let face = (datum.name(), plane.label().to_owned());
        match context_plane(state, (OccurrencePath::root(), name), face) {
            Ok(plane) => state.push(AppAction::StartSketchOn(plane)),
            Err(why) => state.note(why, NoteKind::Error),
        }
        return;
    }
    let source = Source { kind: ModelLinkKind::Datum, name: datum.name(), find: None, label: datum.label().to_owned() };
    if let (Err(why), Some(sketch)) = (link(state, &OccurrencePath::root(), vec![source]), state.sketch.as_mut()) {
        sketch.say(why);
    }
}

/// The references of a part, or of one of its sketches, to one component.
pub struct Group {
    /// The component's path; empty for the assembly itself.
    pub component: String,
    /// Its name.
    pub name: String,
    /// The assembly's name.
    pub assembly: String,
    planes: usize,
    curves: usize,
    /// Why one of them could not be followed.
    pub broken: Option<String>,
    /// The mates that can move the component against the part; `None` while the assembly
    /// is not open, when nobody can tell.
    pub mates: Option<Vec<String>>,
    /// The assembly's mates leave some motion free, which can move it too.
    loose: bool,
}

impl Group {
    /// "the sketch plane and 2 curves".
    pub fn holds(&self) -> String {
        let plane = match self.planes {
            0 => None,
            1 => Some("the sketch plane".to_owned()),
            n => Some(format!("{n} sketch planes")),
        };
        let curves = match self.curves {
            0 => None,
            1 => Some("1 curve".to_owned()),
            n => Some(format!("{n} curves")),
        };
        and_list(&plane.into_iter().chain(curves).collect::<Vec<_>>())
    }

    /// What can happen to the references, for people.
    fn outlook(&self) -> String {
        match (&self.broken, &self.mates) {
            (Some(why), _) => format!("Lost: {why}. The sketch keeps the last shape."),
            (None, None) => format!("Follows it while {} is open.", self.assembly),
            (None, Some(mates)) if mates.is_empty() => "No mate holds the two parts, so moving either moves it.".into(),
            (None, Some(mates)) => {
                let one = if mates.len() == 1 { "Mate that" } else { "Mates that" };
                let free = if self.loose { " So may motion the mates leave free." } else { "" };
                format!("{one} may break it: {}.{free}", and_list(mates))
            }
        }
    }
}

/// The open part's in-context references by component, or those of one sketch.
pub fn groups(state: &AppState, sketch: Option<crate::document::FeatureId>) -> Vec<Group> {
    let sketch = sketch.map(crate::document::model_id);
    let open = state.assembly.session.as_ref();
    let mut out: Vec<(String, Group)> = Vec::new();
    for (feature, r) in soliddraft_model::context::all(state.doc.model().features()) {
        if sketch.is_some_and(|id| id != feature) {
            continue;
        }
        let at = out.iter().position(|(assembly, g)| assembly == r.assembly && g.component == r.component);
        let at = at.unwrap_or_else(|| {
            let mates = open.filter(|s| s.doc.id().to_string() == r.assembly).and_then(|s| {
                let (own, other) = (r.own.parse().ok()?, r.component.parse().ok()?);
                Some(s.doc.mates_between(&own, &other))
            });
            let group = Group {
                component: r.component.to_owned(),
                name: r.component_name.to_owned(),
                assembly: r.assembly_name.to_owned(),
                planes: 0,
                curves: 0,
                broken: None,
                mates,
                loose: open.and_then(|s| s.doc.known_solver()).is_none_or(|s| s.state != SolverState::Solved),
            };
            out.push((r.assembly.to_owned(), group));
            out.len() - 1
        });
        let group = &mut out[at].1;
        *(if r.curve { &mut group.curves } else { &mut group.planes }) += 1;
        if group.broken.is_none() {
            group.broken = r.broken.map(str::to_owned);
        }
    }
    out.into_iter().map(|(_, group)| group).collect()
}

/// The sketch whose in-context references the selection stands for: the selected sketch, or
/// the one folded under the selected feature.
pub(crate) fn selected_sketch(state: &AppState) -> Option<crate::document::FeatureId> {
    let id = state.selected_feature()?;
    let own = state.doc.feature(id)?.kind.sketch();
    let id = own.unwrap_or(id);
    let kind = &state.doc.feature(id)?.kind;
    let crate::document::FeatureKind::Sketch(s) = kind else { return None };
    (!soliddraft_model::context::of_sketch(plane_of(kind), &s.sketch).is_empty()).then_some(id)
}

/// Each component the part or one sketch follows, with the mates that may break the
/// references and a button that cuts them.
pub(crate) fn section(ui: &mut egui::Ui, state: &mut AppState, sketch: Option<crate::document::FeatureId>) {
    for g in groups(state, sketch) {
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(format!("{} · {}", g.name, g.holds())).size(12.0).color(theme::ink()));
            let button = ui.button("Delink").on_hover_text(format!(
                "Keep the shape as it is and stop following {}. One undo brings the link back",
                g.name
            ));
            if button.clicked() {
                state.push(AppAction::Command(Command::Delink { sketch, component: Some(g.component.clone()) }));
            }
        });
        let color = if g.broken.is_some() { theme::warn() } else { theme::muted() };
        ui.add(egui::Label::new(egui::RichText::new(g.outlook()).size(11.0).color(color)).wrap());
        ui.add_space(4.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use soliddraft_assembly::{OpenOptions, Placement, Step, component_path};
    use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
    use soliddraft_model::query::Side;

    /// A folder of its own that goes when the test ends.
    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("soliddraft-links-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }

        /// A round bar 8 mm thick and 12 mm long up its own Z, saved under `name`.
        fn bar(&self, name: &str) -> (std::path::PathBuf, crate::document::Document) {
            let mut doc = crate::startup::new_document();
            let params = crate::document::ExtrudeParams {
                profile: crate::document::ProfileKind::Circle { diameter: 8.0 },
                plane: crate::document::PlaneKind::Top,
                depth: 12.0,
                ..Default::default()
            };
            doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
            let path = self.0.join(name);
            // Not through the window's file layer, whose recent list all tests share.
            doc.model().save(&path).unwrap();
            (path, doc)
        }

        fn assembly(&self, name: &str) -> (std::path::PathBuf, AssemblyDocument) {
            let options = OpenOptions {
                display: Some(Arc::new(KernelSource::new(crate::startup::kernel()))),
                revisions: Some(Arc::new(CacheOnlyStore::new())),
                ..OpenOptions::default()
            };
            let mut doc = AssemblyDocument::new_with(name, options);
            let path = self.0.join(name);
            doc.save(Some(&path)).unwrap();
            (path, doc)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn reference(from: &Path, to: &Path) -> DocRef {
        let id = identify_file(to).unwrap();
        let mut r = DocRef::new(id.id, id.kind, "", id.revision);
        r.set_path(from, to);
        r
    }

    fn near(a: Vec3, b: [f64; 3]) {
        assert!(a.distance(Vec3::new(b[0], b[1], b[2])) < 1e-9, "{a:?} against {b:?}");
    }

    /// A bar turned a quarter about X inside a turned sub-assembly gives the plate its rim
    /// and its outline where the assembly has them, in the plate's own moved frame.
    #[test]
    fn a_turned_part_in_a_turned_sub_assembly_gives_its_rim_and_outline() {
        let folder = Folder::new("turned");
        let (bar, source) = folder.bar("bar.dwprt");
        let (plate, _) = folder.bar("plate.dwprt");
        let quarter = std::f64::consts::FRAC_PI_2;
        let (sub_path, mut sub) = folder.assembly("sub.dwasm");
        // The bar lies along the sub-assembly's -Y from (5, 0, 0).
        let lying = Placement::new(glam::DQuat::from_rotation_x(quarter), DVec3::new(5.0, 0.0, 0.0));
        let held = sub.insert(reference(&sub_path, &bar), lying).unwrap();
        sub.finish_loading();
        sub.save(None).unwrap();
        let (root, mut doc) = folder.assembly("rig.dwasm");
        // In the rig it lies along +X from (0, 5, 7).
        let turned = Placement::new(glam::DQuat::from_rotation_z(quarter), DVec3::new(0.0, 0.0, 7.0));
        let sub = doc.insert(reference(&root, &sub_path), turned).unwrap();
        let own = doc.insert(reference(&root, &plate), Placement::translation(DVec3::new(1.0, 2.0, 3.0))).unwrap();
        doc.finish_loading();
        let (own, there) = (component_path(own), component_path(sub).child(Step::component(held)));

        let model = source.model();
        let side = |side| model.find_faces(&FaceQuery { side: Some(side), ..FaceQuery::default() })[0];
        let topology = model.kernel().topology(model.body().unwrap()).unwrap();
        let rim = topology.face(side(Side::Top)).unwrap().edges[0];
        let wall = topology.faces.iter().find(|f| f.normal.is_none()).unwrap().id;
        let assembly = doc.id().to_string();
        let link = |kind, name: String| ModelLink {
            entities: Vec::new(),
            kind,
            reference: name.into(),
            label: String::new(),
            context: Some(Box::new(LinkContext {
                assembly: assembly.clone(),
                assembly_name: String::new(),
                own: own.to_string(),
                component: there.to_string(),
                component_name: String::new(),
                document: model.id().to_string(),
                find: None,
                curves: Vec::new(),
                points: Vec::new(),
                broken: None,
            })),
            missing: None,
        };
        let rim = link(ModelLinkKind::Edge, serde_json::to_string(&model.edge_ref(rim).unwrap()).unwrap());
        let wall = link(ModelLinkKind::Silhouette, serde_json::to_string(&model.face_ref(wall).unwrap()).unwrap());
        let kernel = crate::startup::kernel();

        let read_rim = read(&mut doc, &kernel, &rim, Some(Vec3::Z)).unwrap().context.unwrap();
        let on_rim: Vec<Vec3> = read_rim.curves.iter().flat_map(|c| [0.0, 0.3, 0.7].map(|t| c.point_at(t))).collect();
        for p in on_rim {
            // The far end is at x = 12 in the rig, 11 in the plate; its axis at y = 3, z = 4.
            assert!((p.x - 11.0).abs() < 1e-9 && ((p.y - 3.0).hypot(p.z - 4.0) - 4.0).abs() < 1e-9, "{p:?}");
        }
        // From above the bar is two lines along X, 4 mm either side of its axis.
        let outline = read(&mut doc, &kernel, &wall, Some(Vec3::Z)).unwrap().context.unwrap();
        let mut sides: Vec<f64> = outline.curves.iter().map(|c| c.start().y).collect();
        sides.sort_by(f64::total_cmp);
        assert!(sides.len() == 2 && (sides[0] + 1.0).abs() < 1e-9 && (sides[1] - 7.0).abs() < 1e-9, "{sides:?}");
        assert!(outline.curves.iter().all(|c| (c.start().distance(c.end()) - 12.0).abs() < 1e-9));

        // The assembly's X axis passes the plate at (-1, -2, -3).
        let mut axis = link(ModelLinkKind::Datum, AssemblyDatum::Axis(DatumAxis::X).name());
        axis.context.as_mut().unwrap().component = String::new();
        let axis = read(&mut doc, &kernel, &axis, None).unwrap().context.unwrap();
        near(axis.curves[0].point_at(0.5), [-1.0, -2.0, -3.0]);
        assert!(same(&rim, &rim) && !same(&rim, &wall));
    }

    /// a follows b in this assembly and b followed c in another one, so c may not follow a.
    #[test]
    fn a_loop_through_a_third_part_is_named_whichever_assembly_made_it() {
        let folder = Folder::new("loop");
        let files = ["a", "b", "c"].map(|n| folder.bar(&format!("{n}.dwprt")));
        let ids = files.each_ref().map(|(_, doc)| doc.model().id().to_string());
        let (root, mut rig) = folder.assembly("rig.dwasm");
        for (from, to, assembly) in [(0, 1, rig.id().to_string()), (1, 2, "another assembly".to_owned())] {
            let part = soliddraft_model::Document::open(&files[from].0, crate::startup::kernel()).unwrap();
            let mut doc = crate::document::Document::from_model(part);
            let mut face = ContextFace::new((assembly, "Rig"), "9", ("8", "part<8>"), ("{}", "End cap"), Plane::XY);
            face.document.clone_from(&ids[to]);
            let plane = SketchPlane::Context { context: Box::new(face), offset: 0.0 };
            doc.apply(Command::AddSketch { plane }).unwrap();
            doc.model().save(&files[from].0).unwrap();
        }
        let placed = files.each_ref().map(|(path, _)| {
            let id = rig.insert(reference(&root, path), Placement::IDENTITY).unwrap();
            component_path(id)
        });
        rig.finish_loading();
        let kernel = crate::startup::kernel();
        let [a, b, c] = placed.map(|p| rig.placed_occurrence(&p).unwrap());
        let refused = refuse_loop(&mut rig, &kernel, &c, &a).unwrap_err();
        assert!(refused.starts_with("c would depend on itself: c → a → b → c. Delink c in b"), "{refused}");
        assert!(refuse_loop(&mut rig, &kernel, &c, &c).unwrap_err().contains("c → c. It is another copy"));
        assert!(refuse_loop(&mut rig, &kernel, &a, &c).is_ok() && refuse_loop(&mut rig, &kernel, &a, &b).is_ok());
    }
}
