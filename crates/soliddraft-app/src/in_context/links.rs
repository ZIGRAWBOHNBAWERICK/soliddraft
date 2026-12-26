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
struct Pick {
    kind: ModelLinkKind,
    /// Its persistent name; empty when it has only a query.
    name: String,
    /// The query that finds it by what it is, for an edge without a name.
    find: Option<serde_json::Value>,
    label: String,
}

/// A way one part follows another. Every way there is belongs in [`follows`], which the loop
/// check walks.
#[derive(Clone, Copy, PartialEq)]
enum Follows {
    /// A sketch takes its geometry in an assembly.
    InContext,
    /// It is the other's opposite hand, made again when the other changes.
    OppositeHand,
}

/// A part another one follows, and how.
struct Followed {
    how: Follows,
    document: String,
    /// Its definition in the open assembly, when that holds the part.
    definition: Option<DefinitionIndex>,
    name: String,
}

/// Every part that `part` follows.
fn follows(doc: &AssemblyDocument, part: &soliddraft_model::Document) -> Vec<Followed> {
    let placed: Vec<PlacedOccurrence> = doc.placed_occurrences().into_iter().filter(|o| !o.is_assembly()).collect();
    let at = |how, found: Option<&PlacedOccurrence>, document: &str, name: &str| match found {
        Some(o) => Some(Followed {
            how,
            document: o.document().to_string(),
            definition: Some(o.definition),
            name: o.definition_label.clone(),
        }),
        None if document.is_empty() => None,
        None => Some(Followed { how, document: document.to_owned(), definition: None, name: name.to_owned() }),
    };
    let assembly = doc.id().to_string();
    let references = soliddraft_model::context::all(part.features());
    let in_context = references.iter().filter_map(|(_, r)| {
        let found = placed.iter().find(|o| match r.document {
            "" => r.assembly == assembly && o.path.to_string() == r.component,
            document => o.document().to_string() == document,
        });
        at(Follows::InContext, found, r.document, r.component_name)
    });
    // With edits of its own an opposite hand is never made again, so it follows nothing.
    let source = part.opposite_of().filter(|_| !part.edited_since_made()).and_then(|of| {
        let document = of.document.to_string();
        let found = placed.iter().find(|o| o.document() == of.document);
        let name = Path::new(&of.path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        at(Follows::OppositeHand, found, &document, &name)
    });
    in_context.chain(source).collect()
}

/// Refuses a reference from the part at `own` to `other` when `other` already follows that
/// part, itself or through the parts it follows, and says which parts form the loop. A part
/// on the way that cannot be read refuses a `new` reference, for nobody can tell whether it
/// closes a loop; one the user already has stays.
pub(super) fn refuse_loop(
    doc: &mut AssemblyDocument,
    kernel: &Arc<dyn Kernel>,
    own: &PlacedOccurrence,
    other: &PlacedOccurrence,
    new: bool,
) -> Result<(), String> {
    let me = own.document().to_string();
    let part = &own.definition_label;
    let mut seen: Vec<String> = Vec::new();
    // Each chain starts at `other`; every part on it follows the next one the way that says.
    let start = (
        other.document().to_string(),
        Some(other.definition),
        vec![(Follows::InContext, other.definition_label.clone())],
    );
    let mut open = vec![start];
    while let Some((id, definition, chain)) = open.pop() {
        if id == me {
            let names: Vec<&str> = chain.iter().map(|(_, name)| name.as_str()).collect();
            let hops: Vec<_> = chain.windows(2).map(|w| (w[0].1.as_str(), w[1].0, w[1].1.as_str())).collect();
            let way_out = match (hops.iter().rev().find(|(_, how, _)| *how == Follows::InContext), hops.last()) {
                (Some((from, _, to)), _) => format!("Delink {to} in {from}, or follow a different part."),
                (None, Some((from, _, to))) => {
                    format!("{from} is the opposite hand of {to} and is made from it; follow a different part.")
                }
                (None, None) => "It is another copy of this part; follow a different one.".to_owned(),
            };
            return Err(format!("{part} would depend on itself: {part} → {}. {way_out}", names.join(" → ")));
        }
        // A part this assembly does not hold cannot be read from here.
        let Some(definition) = definition.filter(|_| !seen.contains(&id)) else { continue };
        seen.push(id);
        let name = chain.last().map(|(_, name)| name.clone()).unwrap_or_default();
        let read = doc.exact(definition, &KernelSource::new(kernel.clone()));
        let read = read.map_err(|why| format!("{name} could not be read: {why}"));
        let next = read.and_then(|part| match part.lock() {
            Ok(part) => Ok(follows(doc, &part)),
            Err(_) => Err(format!("{name} is busy")),
        });
        match next {
            Ok(next) => open.extend(
                next.into_iter()
                    .map(|f| (f.document, f.definition, chain.iter().cloned().chain([(f.how, f.name)]).collect())),
            ),
            Err(why) if new => return Err(why),
            Err(_) => {}
        }
    }
    Ok(())
}

/// `link` read afresh from the open assembly: its curves, in the part's frame, and the
/// names its source has now. `normal` is the sketch's, along which an outline is seen.
pub(super) fn read(
    doc: &mut AssemblyDocument,
    kernel: &Arc<dyn Kernel>,
    reader: Reader,
    link: &ModelLink,
    normal: Option<Vec3>,
) -> Result<ModelLink, String> {
    let c = link.context.as_deref().ok_or("it is not an in-context reference")?;
    let (own, other) = ends(doc, kernel, reader, &c.own, (&c.component, &c.component_name), &c.document)?;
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
    let Source { curves, name, label, find } = match link.kind {
        ModelLinkKind::Edge => edge_curves(&part, name, c.find.as_ref())?,
        ModelLinkKind::Silhouette => {
            let n = normal.ok_or("the sketch has no plane")?;
            let n = into_own.inverse().rotate(DVec3::new(n.x, n.y, n.z));
            outline(&part, name, c.find.as_ref(), Vec3::new(n.x, n.y, n.z))?
        }
        ModelLinkKind::Datum | ModelLinkKind::Corner => return Err("a part has no such geometry".into()),
    };
    let place = rigid(&into_own);
    now.curves = curves.iter().map(|c| place.curve(c)).collect();
    now.component_name.clone_from(&other.label);
    now.find = find;
    out.reference = name.into();
    out.label = format!("{} · {label}", other.label);
    out.context = Some(Box::new(now));
    Ok(out)
}

/// An edge or an outline as its part has it now.
struct Source {
    /// Its curves in the part's frame.
    curves: Vec<Curve3>,
    name: String,
    label: String,
    /// What tells it apart now, for when its name is gone. Asked for at every reading: the
    /// query of an earlier one may by now fit something else.
    find: Option<serde_json::Value>,
}

/// The edge named `name` or found by `find`.
fn edge_curves(
    part: &soliddraft_model::Document,
    name: &str,
    find: Option<&serde_json::Value>,
) -> Result<Source, String> {
    let mut why = "the edge is gone".to_owned();
    let read = |body, edge| part.kernel().edge_curve(body, edge).map_err(|_| "the edge could not be read".to_owned());
    if let Ok(r) = serde_json::from_str::<EdgeRef>(name) {
        for (_, body) in part.live_bodies() {
            match part.resolve_edge(&r, body) {
                Ok(edge) => {
                    let (curves, find) = (vec![read(body, edge)?], edge_query(part, edge));
                    return Ok(Source { curves, name: name.to_owned(), label: r.label.to_string(), find });
                }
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
        return Ok(Source { curves: vec![read(body, edge)?], name, label, find: edge_query(part, edge) });
    }
    Err(why)
}

/// The outline, seen along `normal`, of the face named `name` or found by `find`.
fn outline(
    part: &soliddraft_model::Document,
    name: &str,
    find: Option<&serde_json::Value>,
    normal: Vec3,
) -> Result<Source, String> {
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
    let find = faces.first().and_then(|f| part.query_of_face(*f)).and_then(|q| serde_json::to_value(q).ok());
    Ok(Source { curves, name, label, find })
}

/// What tells `edge` apart from every other edge of `part`, if anything does.
fn edge_query(part: &soliddraft_model::Document, edge: soliddraft_kernel_api::EdgeId) -> Option<serde_json::Value> {
    part.query_of_edge(edge).and_then(|q| serde_json::to_value(q).ok())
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
        && p.find == q.find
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
fn named_edge(part: &soliddraft_model::Document, edge: soliddraft_kernel_api::EdgeId) -> Option<Pick> {
    let named = part.edge_ref(edge).ok();
    let find = edge_query(part, edge);
    if named.is_none() && find.is_none() {
        return None;
    }
    let label = named.as_ref().map_or_else(|| "Edge".to_owned(), |r| r.label.to_string());
    let name = named.and_then(|r| serde_json::to_string(&r).ok()).unwrap_or_default();
    Some(Pick { kind: ModelLinkKind::Edge, name, find, label })
}

const UNNAMED: &str = "That has no lasting name to follow";

/// The exact edge of the component at `path` that the point `at`, in the part's frame, was
/// drawn for: the one that passes nearest it.
fn edge_source(state: &mut AppState, path: &OccurrencePath, at: glam::Vec3) -> Result<Pick, String> {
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
fn face_sources(state: &mut AppState, met: &ContextPick, tool: Option<Tool>) -> Result<Vec<Pick>, String> {
    let (part, _) = other_part(state, &met.path)?;
    let part = part.lock().map_err(|_| format!("{} is busy", met.component))?;
    let (body, faces, _) = find_face(&part, &met.face, None, PIECES)?;
    let topology = part.kernel().topology(body).map_err(|e| e.to_string())?;
    if tool == Some(Tool::Silhouette) {
        if faces.iter().any(|f| topology.face(*f).is_some_and(|f| f.normal.is_some())) {
            return Err("A flat face has no outline of its own; Convert entities projects its edges".into());
        }
        let (name, label) = (met.face.clone(), met.face_label.clone());
        return Ok(vec![Pick { kind: ModelLinkKind::Silhouette, name, find: None, label }]);
    }
    let around: std::collections::BTreeSet<_> =
        faces.iter().filter_map(|f| topology.face(*f)).flat_map(|f| f.edges.iter().copied()).collect();
    let found: Vec<Pick> = around
        .into_iter()
        .filter(|e| !crate::fillet_collect::smooth(part.kernel().as_ref(), body, &topology, *e))
        .filter_map(|edge| named_edge(&part, edge))
        .collect();
    if found.is_empty() { Err(UNNAMED.into()) } else { Ok(found) }
}

/// Projects `found` of the component at `path`, or of the assembly for the root's path,
/// onto the open sketch and links each to its source. The sketch edit is queued.
fn link(state: &mut AppState, path: &OccurrencePath, found: Vec<Pick>) -> Result<(), String> {
    let kernel = state.doc.kernel().clone();
    let reader = Reader { part: state.doc.model().id(), new: true };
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
            attachment: false,
            context: Some(Box::new(context)),
            missing: None,
        };
        let mut new = match read(&mut s.doc, &kernel, reader, &new, Some(sketch.plane.normal)) {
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
    let source = Pick { kind: ModelLinkKind::Datum, name: datum.name(), find: None, label: datum.label().to_owned() };
    if let (Err(why), Some(sketch)) = (link(state, &OccurrencePath::root(), vec![source]), state.sketch.as_mut()) {
        sketch.say(why);
    }
}

/// The references of a part, or of one of its sketches, to one component.
pub struct Group {
    /// The assembly's document id: a component's path means something only in its assembly.
    pub assembly_id: String,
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
    /// Both parts are fixed, so neither mates nor a drag move it.
    held: bool,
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
            (None, Some(_)) if self.held => "Both are fixed, so nothing moves it until one is floated.".into(),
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
    let mut out: Vec<Group> = Vec::new();
    for (feature, r) in soliddraft_model::context::all(state.doc.model().features()) {
        if sketch.is_some_and(|id| id != feature) {
            continue;
        }
        let at = out.iter().position(|g| g.assembly_id == r.assembly && g.component == r.component);
        let at = at.unwrap_or_else(|| {
            let placing = open.filter(|s| s.doc.id().to_string() == r.assembly).and_then(|s| {
                let (own, other) = (r.own.parse().ok()?, r.component.parse().ok()?);
                Some((s.doc.mates_between(&own, &other), s.doc.held_together(&own, &other)))
            });
            let held = placing.as_ref().is_some_and(|(_, held)| *held);
            out.push(Group {
                assembly_id: r.assembly.to_owned(),
                component: r.component.to_owned(),
                name: r.component_name.to_owned(),
                assembly: r.assembly_name.to_owned(),
                planes: 0,
                curves: 0,
                broken: None,
                mates: placing.map(|(mates, _)| mates),
                held,
                loose: open.and_then(|s| s.doc.known_solver()).is_none_or(|s| s.state != SolverState::Solved),
            });
            out.len() - 1
        });
        let group = &mut out[at];
        *(if r.curve { &mut group.curves } else { &mut group.planes }) += 1;
        if group.broken.is_none() {
            group.broken = r.broken.map(str::to_owned);
        }
    }
    out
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
                let component = Some((g.assembly_id.clone(), g.component.clone()));
                state.push(AppAction::Command(Command::Delink { sketch, component }));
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
            attachment: false,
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
        let reader = Reader { part: doc.placed_occurrence(&own).unwrap().document(), new: false };

        let read_rim = read(&mut doc, &kernel, reader, &rim, Some(Vec3::Z)).unwrap().context.unwrap();
        let on_rim: Vec<Vec3> = read_rim.curves.iter().flat_map(|c| [0.0, 0.3, 0.7].map(|t| c.point_at(t))).collect();
        for p in on_rim {
            // The far end is at x = 12 in the rig, 11 in the plate; its axis at y = 3, z = 4.
            assert!((p.x - 11.0).abs() < 1e-9 && ((p.y - 3.0).hypot(p.z - 4.0) - 4.0).abs() < 1e-9, "{p:?}");
        }
        // From above the bar is two lines along X, 4 mm either side of its axis.
        let outline = read(&mut doc, &kernel, reader, &wall, Some(Vec3::Z)).unwrap().context.unwrap();
        let mut sides: Vec<f64> = outline.curves.iter().map(|c| c.start().y).collect();
        sides.sort_by(f64::total_cmp);
        assert!(sides.len() == 2 && (sides[0] + 1.0).abs() < 1e-9 && (sides[1] - 7.0).abs() < 1e-9, "{sides:?}");
        assert!(outline.curves.iter().all(|c| (c.start().distance(c.end()) - 12.0).abs() < 1e-9));

        // The assembly's X axis passes the plate at (-1, -2, -3).
        let mut axis = link(ModelLinkKind::Datum, AssemblyDatum::Axis(DatumAxis::X).name());
        axis.context.as_mut().unwrap().component = String::new();
        let axis = read(&mut doc, &kernel, reader, &axis, None).unwrap().context.unwrap();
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
        let refused = refuse_loop(&mut rig, &kernel, &c, &a, true).unwrap_err();
        assert!(refused.starts_with("c would depend on itself: c → a → b → c. Delink c in b"), "{refused}");
        assert!(refuse_loop(&mut rig, &kernel, &c, &c, true).unwrap_err().contains("c → c. It is another copy"));
        assert!([&c, &b].iter().all(|to| refuse_loop(&mut rig, &kernel, &a, to, true).is_ok()));
    }

    use soliddraft_kernel_api::{CurveKind, EdgeId};
    use soliddraft_model::sketch::{EntityKind, ORIGIN, P2, Sketch, solve::solve};
    use soliddraft_model::{Command as Do, Document as Part, FeatureId, FeatureKind};

    /// A block 60 by 40 by 10 with a through hole for each circle of the cut's sketch: the
    /// part, that sketch's feature and the sketch, which has one hole at (-10, 0).
    fn drilled(path: &Path) -> (Part, FeatureId, Sketch) {
        use soliddraft_model::{EndCondition, ExtrudeFeature, ExtrudeOp, ProfileSource, SketchFeature};
        let mut d = Part::new("Block", crate::startup::kernel());
        let mut add = |kind| {
            let add = Do::AddFeature { kind, name: None, position: None, via_assistant: false };
            d.execute(add).unwrap().created.unwrap()
        };
        let top = |offset| soliddraft_model::SketchPlane::Datum { datum: DatumPlane::Top, offset };
        let pull = |feature, operation, reverse| {
            FeatureKind::Extrude(ExtrudeFeature {
                profile: ProfileSource::Sketch { feature },
                operation,
                end: EndCondition::Blind { depth: 10.0 },
                reverse,
                options: Default::default(),
            })
        };
        let mut outline = Sketch::new();
        outline.rectangle(P2::ZERO, 60.0, 40.0).unwrap();
        solve(&mut outline, None, true);
        let outline = add(FeatureKind::Sketch(SketchFeature { plane: top(0.0), sketch: outline }));
        add(pull(outline, ExtrudeOp::Boss, false));
        let mut holes = Sketch::new();
        holes.add(EntityKind::Circle { center: P2::new(-10.0, 0.0), radius: 4.0 }, false);
        let cut = add(FeatureKind::Sketch(SketchFeature { plane: top(10.0), sketch: holes.clone() }));
        add(pull(cut, ExtrudeOp::Cut, true));
        d.save(path).unwrap();
        (d, cut, holes)
    }

    fn redraw(d: &mut Part, sketch: FeatureId, now: &Sketch, path: &Path) {
        let mut kind = d.feature(sketch).unwrap().kind.clone();
        let FeatureKind::Sketch(f) = &mut kind else { panic!() };
        f.sketch = now.clone();
        d.execute(Do::EditFeature { id: sketch, kind }).unwrap();
        d.save(path).unwrap();
    }

    /// An assembly of the part `own` at the origin, which starts fixed as the first part in, and
    /// `there`, which floats.
    fn rig(
        folder: &Folder,
        name: &str,
        own: &Path,
        there: (&Path, Placement),
    ) -> (AssemblyDocument, [PlacedOccurrence; 2]) {
        let (root, mut doc) = folder.assembly(name);
        let own = component_path(doc.insert(reference(&root, own), Placement::IDENTITY).unwrap());
        let there = component_path(doc.insert(reference(&root, there.0), there.1).unwrap());
        doc.finish_loading();
        let placed = [&own, &there].map(|p| doc.placed_occurrence(p).unwrap());
        (doc, placed)
    }

    /// A new link from `own` to `edge` of `part`, placed at `there`.
    fn new_link(doc: &AssemblyDocument, [own, there]: &[PlacedOccurrence; 2], part: &Part, edge: EdgeId) -> ModelLink {
        let pick = named_edge(part, edge).expect("a named edge");
        ModelLink {
            entities: Vec::new(),
            kind: ModelLinkKind::Edge,
            reference: pick.name.into(),
            label: pick.label,
            attachment: false,
            context: Some(Box::new(LinkContext {
                assembly: doc.id().to_string(),
                assembly_name: String::new(),
                own: own.path.to_string(),
                component: there.path.to_string(),
                component_name: String::new(),
                document: part.id().to_string(),
                find: pick.find,
                curves: Vec::new(),
                points: Vec::new(),
                broken: None,
            })),
            missing: None,
        }
    }

    fn edge_of(part: &Part, which: impl Fn(&soliddraft_kernel_api::EdgeInfo) -> bool) -> EdgeId {
        let topology = part.kernel().topology(part.body().unwrap()).unwrap();
        topology.edges.iter().find(|e| which(e)).unwrap().id
    }

    /// The base's hole is linked while it is the only one. A second one is drawn and the link
    /// read; then the first goes. "The cylinder of the cut" now fits the second, which nobody
    /// picked.
    #[test]
    fn a_deleted_hole_is_lost_and_never_another_hole() {
        let folder = Folder::new("another-hole");
        let base = folder.0.join("base.dwprt");
        let (mut part, cut, mut holes) = drilled(&base);
        let (plate, _) = folder.bar("plate.dwprt");
        let kernel = crate::startup::kernel();
        let there = (base.as_path(), Placement::IDENTITY);
        let (mut doc, placed) = rig(&folder, "one.dwasm", &plate, there);
        let reader = Reader { part: placed[0].document(), new: false };
        let rim = edge_of(&part, |e| e.curve != CurveKind::Line && (e.bbox.min.z - 10.0).abs() < 0.02);
        let link = new_link(&doc, &placed, &part, rim);
        let first = read(&mut doc, &kernel, reader, &link, None).unwrap();
        assert!(first.context.as_ref().unwrap().find.is_some());

        let hole = holes.entities.iter().find(|e| !e.construction && e.id != ORIGIN).unwrap().id;
        holes.add(EntityKind::Circle { center: P2::new(12.0, 0.0), radius: 4.0 }, false);
        redraw(&mut part, cut, &holes, &base);
        let (mut doc, _) = rig(&folder, "two.dwasm", &plate, there);
        let second = read(&mut doc, &kernel, reader, &first, None).unwrap();
        assert!(!same(&first, &second), "what finds it changed, which is kept");
        assert_eq!(second.context.as_ref().unwrap().find, None, "two holes fit now");

        holes.remove_entity(hole);
        redraw(&mut part, cut, &holes, &base);
        let (mut doc, _) = rig(&folder, "three.dwasm", &plate, there);
        assert!(read(&mut doc, &kernel, reader, &second, None).is_err(), "moved to the other hole");
    }

    /// A part whose sketch on the Top plane holds `link`, open beside the assembly `doc`.
    fn following(doc: AssemblyDocument, own: &Path, link: ModelLink) -> (AppState, crate::document::FeatureId) {
        let part = Part::open(own, crate::startup::kernel()).unwrap();
        let mut open = crate::document::Document::from_model(part);
        let plane = SketchPlane::Reference { plane: crate::document::PlaneKind::Top, offset: 0.0 };
        open.apply(Command::AddSketch { plane }).unwrap();
        let id = open.features.last().unwrap().id;
        let kernel = open.kernel().clone();
        let mut state = AppState::new(open);
        let mut doc = doc;
        let reader = Reader { part: state.doc.model().id(), new: true };
        let mut link = read(&mut doc, &kernel, reader, &link, Some(Vec3::Z)).unwrap();
        let mut sketch = Sketch::new();
        let kinds = soliddraft_model::project_context(link.context.as_ref().unwrap(), &Plane::XY);
        link.entities = kinds.into_iter().map(|kind| sketch.add(kind, false)).collect();
        sketch.links.push(link);
        state.doc.apply(Command::EditSketch { id, sketch }).unwrap();
        let scene = soliddraft_assembly::Scene::new(&mut doc);
        state.assembly.session = Some(AssemblySession::new(doc, scene));
        (state, id)
    }

    fn place(state: &mut AppState, path: &OccurrencePath, to: Placement) {
        let doc = &mut state.assembly.session.as_mut().unwrap().doc;
        doc.begin_drag(path.clone()).unwrap();
        doc.preview_drag(to).unwrap();
        doc.commit_drag().unwrap();
    }

    /// The base is turned so the linked edge runs along the sketch's normal, and back.
    #[test]
    fn an_edge_that_projects_to_nothing_is_lost_and_found_when_it_comes_back() {
        let folder = Folder::new("turned-edge");
        let base = folder.0.join("base.dwprt");
        let (part, ..) = drilled(&base);
        let (plate, _) = folder.bar("plate.dwprt");
        let (doc, placed) = rig(&folder, "rig.dwasm", &plate, (&base, Placement::IDENTITY));
        let along_x = edge_of(&part, |e| e.curve == CurveKind::Line && e.bbox.max.x - e.bbox.min.x > 50.0);
        let link = new_link(&doc, &placed, &part, along_x);
        let (mut state, id) = following(doc, &plate, link);
        let line = |state: &AppState| {
            let FeatureKind::Sketch(s) = &state.doc.model().feature(crate::document::model_id(id)).unwrap().kind else {
                panic!()
            };
            s.sketch.entity(s.sketch.links[0].entities[0]).unwrap().kind.clone()
        };
        let there = &placed[1].path;
        place(&mut state, there, Placement::translation(DVec3::new(5.0, 0.0, 0.0)));
        assert_eq!(follow_now(&mut state).unwrap(), (1, Vec::new()));
        let last = line(&state);
        let upright = Placement::new(glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2), DVec3::ZERO);
        place(&mut state, there, upright);
        let (_, broken) = follow_now(&mut state).unwrap();
        assert!(broken[0].contains("projects to nothing"), "{broken:?}");
        assert_eq!(line(&state), last);
        assert!(groups(&state, Some(id))[0].broken.is_some());
        place(&mut state, there, Placement::IDENTITY);
        follow_now(&mut state).unwrap();
        assert!(groups(&state, Some(id))[0].broken.is_none() && line(&state) != last);
    }

    /// Fix and Float say what a drag may move, not what a reference reads: the hole is followed
    /// when its fixed part is redrawn, when this part moves instead, and when it is floated and
    /// moved.
    #[test]
    fn a_reference_follows_a_source_that_is_fixed_or_floated() {
        let folder = Folder::new("fixed");
        let base = folder.0.join("base.dwprt");
        let (mut part, cut, mut holes) = drilled(&base);
        let (plate, _) = folder.bar("plate.dwprt");
        let (doc, placed) = rig(&folder, "rig.dwasm", &plate, (&base, Placement::IDENTITY));
        let [own, there] = placed.each_ref().map(|p| p.path.clone());
        assert!(doc.is_fixed(&own) && !doc.is_fixed(&there), "the first part inserted starts fixed");
        let link = new_link(&doc, &placed, &part, edge_of(&part, |e| e.curve != CurveKind::Line));
        let (mut state, id) = following(doc, &plate, link);
        let fix = |state: &mut AppState, path: &OccurrencePath, fixed| {
            let doc = &mut state.assembly.session.as_mut().unwrap().doc;
            doc.set_fixed(&[path.steps()[0].component], fixed).unwrap();
        };
        // Reads the reference, which must have changed and not broken, and gives the hole's
        // place in the saved sketch.
        let followed = |state: &mut AppState| {
            assert_eq!(follow_now(state).unwrap(), (1, Vec::new()));
            let kind = &state.doc.model().feature(crate::document::model_id(id)).unwrap().kind;
            let FeatureKind::Sketch(s) = kind else { panic!() };
            let at = s.sketch.entity(s.sketch.links[0].entities[0]).unwrap().point(0).unwrap();
            (at.u.round(), at.v.round())
        };
        let to = |x, y| Placement::translation(DVec3::new(x, y, 0.0));

        fix(&mut state, &there, true);
        assert!(groups(&state, Some(id))[0].outlook().starts_with("Both are fixed"));
        assert_eq!(follow_now(&mut state).unwrap(), (0, Vec::new()), "fixing moves nothing");
        let hole = holes.entities.iter_mut().find(|e| matches!(e.kind, EntityKind::Circle { .. })).unwrap();
        hole.kind = EntityKind::Circle { center: P2::new(6.0, 3.0), radius: 4.0 };
        redraw(&mut part, cut, &holes, &base);
        let report = state.assembly.session.as_mut().unwrap().doc.rebuild();
        assert!(report.refusal.is_none(), "{:?}", report.refusal);
        assert_eq!(followed(&mut state), (6.0, 3.0), "redrawn while fixed");

        fix(&mut state, &own, false);
        assert!(!groups(&state, Some(id))[0].outlook().starts_with("Both are fixed"));
        place(&mut state, &own, to(2.0, 0.0));
        assert_eq!(followed(&mut state), (4.0, 3.0), "this part moved and the source is fixed");

        fix(&mut state, &there, false);
        place(&mut state, &there, to(0.0, 10.0));
        assert_eq!(followed(&mut state), (4.0, 13.0), "the source floated and moved");
    }

    /// A pin seen from the side is two lines. Turned on its own axis it looks the same, and each
    /// line stays; turned half round under the sketch, both go with it.
    #[test]
    fn the_outline_of_a_turned_pin_is_followed_and_not_lost() {
        let folder = Folder::new("pin");
        let (pin, source) = folder.bar("pin.dwprt");
        let (plate, _) = folder.bar("plate.dwprt");
        let lying = |deg: f64| {
            let down = glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
            Placement::new(down * glam::DQuat::from_rotation_z(deg.to_radians()), DVec3::new(0.0, 20.0, 0.0))
        };
        let (doc, placed) = rig(&folder, "rig.dwasm", &plate, (&pin, lying(0.0)));
        let model = source.model();
        let mut link = new_link(&doc, &placed, model, edge_of(model, |e| e.curve != CurveKind::Line));
        let topology = model.kernel().topology(model.body().unwrap()).unwrap();
        let wall = topology.faces.iter().find(|f| f.normal.is_none()).unwrap().id;
        link.kind = ModelLinkKind::Silhouette;
        link.reference = serde_json::to_string(&model.face_ref(wall).unwrap()).unwrap().into();
        link.context.as_mut().unwrap().find = None;
        let (mut state, id) = following(doc, &plate, link);
        let sides = |state: &AppState| {
            let built = state.doc.model().built_sketch(crate::document::model_id(id)).unwrap();
            let s = built.linked.as_ref().unwrap();
            assert_eq!(s.missing_links().count(), 0);
            s.links[0].entities.iter().map(|e| s.entity(*e).unwrap().point(0).unwrap().v).collect::<Vec<f64>>()
        };
        let first = sides(&state);
        assert_eq!(first.len(), 2);
        for deg in [40.0, 100.0, 170.0, 200.0, 290.0, 350.0] {
            place(&mut state, &placed[1].path, lying(deg));
            assert_eq!(follow_now(&mut state).unwrap().1, Vec::<String>::new());
            let now = sides(&state);
            assert!(now.iter().zip(&first).all(|(a, b)| (a - b).abs() < 1e-6), "{deg}: {now:?} against {first:?}");
        }
        let round = Placement::new(
            glam::DQuat::from_rotation_z(std::f64::consts::PI) * lying(0.0).rotation,
            lying(0.0).translation,
        );
        place(&mut state, &placed[1].path, round);
        assert_eq!(follow_now(&mut state).unwrap().1, Vec::<String>::new());
        let now = sides(&state);
        assert!((now[0] - first[1]).abs() < 1e-6 && (now[1] - first[0]).abs() < 1e-6, "{now:?} against {first:?}");
    }

    /// A suppressed sketch has no plane to read its curves on. Its links are left alone and
    /// read once it is built again.
    #[test]
    fn a_suppressed_sketch_is_not_marked_lost_and_catches_up_when_it_is_built() {
        let folder = Folder::new("suppressed");
        let base = folder.0.join("base.dwprt");
        let (part, ..) = drilled(&base);
        let (plate, _) = folder.bar("plate.dwprt");
        let (doc, placed) = rig(&folder, "rig.dwasm", &plate, (&base, Placement::IDENTITY));
        let rim = edge_of(&part, |e| e.curve != CurveKind::Line);
        let link = new_link(&doc, &placed, &part, rim);
        let (mut state, id) = following(doc, &plate, link);
        state.doc.apply(Command::Suppress { id, suppressed: true }).unwrap();
        place(&mut state, &placed[1].path, Placement::translation(DVec3::new(5.0, 0.0, 0.0)));
        assert_eq!(follow_now(&mut state).unwrap(), (0, Vec::new()));
        assert!(groups(&state, Some(id))[0].broken.is_none() && !waited(&state));
        state.doc.apply(Command::Suppress { id, suppressed: false }).unwrap();
        assert!(waited(&state));
        assert_eq!(follow_now(&mut state).unwrap(), (1, Vec::new()));
        assert!(!waited(&state));
    }

    /// A part and its opposite hand: the one the other is made from may not follow it, itself
    /// or through a third part.
    #[test]
    fn a_loop_through_an_opposite_hand_is_named() {
        let folder = Folder::new("opposite");
        let (a, source) = folder.bar("a.dwprt");
        let b = folder.0.join("b.dwprt");
        let made = Part::opposite_hand(&std::fs::read(&a).unwrap(), crate::startup::kernel(), "a.dwprt", None).unwrap();
        made.save(&b).unwrap();
        let kernel = crate::startup::kernel();
        let (mut doc, [at_a, at_b]) = rig(&folder, "rig.dwasm", &a, (&b, Placement::IDENTITY));
        let refused = refuse_loop(&mut doc, &kernel, &at_a, &at_b, true).unwrap_err();
        assert_eq!(
            refused,
            "a would depend on itself: a → b → a. b is the opposite hand of a and is made from it; follow a different part."
        );
        assert!(refuse_loop(&mut doc, &kernel, &at_b, &at_a, true).is_ok(), "b is made from a and may follow it");

        // c follows b, so a may not follow c; cutting c's reference is the way out.
        let (c, mut third) = folder.bar("c.dwprt");
        let mut face =
            ContextFace::new((doc.id().to_string(), "Rig"), "9", ("8", "b<1>"), ("{}", "End cap"), Plane::XY);
        face.document = made.id().to_string();
        let plane = SketchPlane::Context { context: Box::new(face), offset: 0.0 };
        third.apply(Command::AddSketch { plane }).unwrap();
        third.model().save(&c).unwrap();
        let root = folder.0.join("rig.dwasm");
        let at_c = component_path(doc.insert(reference(&root, &c), Placement::IDENTITY).unwrap());
        doc.finish_loading();
        let at_c = doc.placed_occurrence(&at_c).unwrap();
        let refused = refuse_loop(&mut doc, &kernel, &at_a, &at_c, true).unwrap_err();
        assert!(refused.contains("a → c → b → a. Delink b in c"), "{refused}");

        // Edited since, b is never made again, so it follows a no more.
        let mut own = crate::document::Document::from_model(made);
        let params = crate::document::ExtrudeParams {
            profile: crate::document::ProfileKind::Circle { diameter: 4.0 },
            plane: crate::document::PlaneKind::Top,
            depth: 20.0,
            ..Default::default()
        };
        own.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
        own.model().save(&b).unwrap();
        let (mut doc, [at_a, at_b]) = rig(&folder, "again.dwasm", &a, (&b, Placement::IDENTITY));
        assert!(refuse_loop(&mut doc, &kernel, &at_a, &at_b, true).is_ok());
        drop(source);
    }

    /// a follows b and b follows c, whose file is gone. a's reference reads as before; only a
    /// new one is refused, for c might follow a.
    #[test]
    fn a_missing_third_part_blocks_new_references_and_keeps_old_ones() {
        let folder = Folder::new("missing-third");
        let base = folder.0.join("b.dwprt");
        let (mut part, ..) = drilled(&base);
        let (a, _) = folder.bar("a.dwprt");
        let (c, third) = folder.bar("c.dwprt");
        let mut face = ContextFace::new(("elsewhere", "Rig"), "9", ("8", "c<1>"), ("{}", "End cap"), Plane::XY);
        face.document = third.model().id().to_string();
        let plane = soliddraft_model::SketchPlane::Context { context: face, offset: 0.0 };
        let sketch = soliddraft_model::SketchFeature { plane, sketch: Sketch::new() };
        let add =
            Do::AddFeature { kind: FeatureKind::Sketch(sketch), name: None, position: None, via_assistant: false };
        part.execute(add).unwrap();
        part.save(&base).unwrap();
        let (root, mut doc) = folder.assembly("rig.dwasm");
        let placed =
            [&a, &base, &c].map(|p| component_path(doc.insert(reference(&root, p), Placement::IDENTITY).unwrap()));
        doc.finish_loading();
        doc.save(None).unwrap();
        std::fs::remove_file(&c).unwrap();
        let options = OpenOptions {
            display: Some(Arc::new(KernelSource::new(crate::startup::kernel()))),
            revisions: Some(Arc::new(CacheOnlyStore::new())),
            ..OpenOptions::default()
        };
        let mut doc = AssemblyDocument::open(&root, options).unwrap();
        doc.finish_loading();
        let placed = [&placed[0], &placed[1]].map(|p| doc.placed_occurrence(p).unwrap());
        let link = new_link(&doc, &placed, &part, edge_of(&part, |e| e.curve != CurveKind::Line));
        let kernel = crate::startup::kernel();
        let me = placed[0].document();
        let why = read(&mut doc, &kernel, Reader { part: me, new: true }, &link, None).unwrap_err();
        assert!(why.contains("c could not be read"), "{why}");
        assert!(read(&mut doc, &kernel, Reader { part: me, new: false }, &link, None).is_ok());
    }

    /// Save As keeps the part's identity, so a copy placed elsewhere reads its references where
    /// the original stands and has the original's shape. A part of another identity found at
    /// that place gives no reading at all.
    #[test]
    fn a_reference_is_read_only_from_where_this_part_stands() {
        let folder = Folder::new("save-as");
        let base = folder.0.join("base.dwprt");
        let (part, ..) = drilled(&base);
        let (plate, original) = folder.bar("plate.dwprt");
        let (mut doc, placed) = rig(&folder, "rig.dwasm", &plate, (&base, Placement::IDENTITY));
        let copy = folder.0.join("copy.dwprt");
        original.model().save(&copy).unwrap();
        let root = folder.0.join("rig.dwasm");
        let aside = Placement::translation(DVec3::new(0.0, 90.0, 0.0));
        doc.insert(reference(&root, &copy), aside).unwrap();
        doc.finish_loading();
        let link = new_link(&doc, &placed, &part, edge_of(&part, |e| e.curve != CurveKind::Line));
        let kernel = crate::startup::kernel();
        let copied = Part::open(&copy, kernel.clone()).unwrap();
        assert_eq!(copied.id(), original.model().id());
        let first = read(&mut doc, &kernel, Reader { part: original.model().id(), new: false }, &link, None).unwrap();
        let again = read(&mut doc, &kernel, Reader { part: copied.id(), new: false }, &first, None).unwrap();
        assert!(same(&first, &again), "the copy keeps the original's shape");
        let stranger = Reader { part: part.id(), new: false };
        let why = read(&mut doc, &kernel, stranger, &first, None).unwrap_err();
        assert!(why.contains("no longer placed where the reference was made"), "{why}");
    }

    /// Two assemblies each have a component at the same path. Delink beside one cuts only that.
    #[test]
    fn delink_cuts_one_assemblys_component_and_not_its_namesake() {
        let mut doc = crate::startup::new_document();
        for assembly in ["rig-a", "rig-b"] {
            let face = ContextFace::new((assembly, assembly), "2", ("1", "base<1>"), ("{}", "End cap"), Plane::XY);
            doc.apply(Command::AddSketch { plane: SketchPlane::Context { context: Box::new(face), offset: 0.0 } })
                .unwrap();
        }
        let mut state = AppState::new(doc);
        let found = groups(&state, None);
        assert_eq!(found.len(), 2);
        let component = Some((found[0].assembly_id.clone(), found[0].component.clone()));
        state.doc.apply(Command::Delink { sketch: None, component }).unwrap();
        let left: Vec<String> = groups(&state, None).into_iter().map(|g| g.assembly_id).collect();
        assert_eq!(left, ["rig-b"]);
    }
}
