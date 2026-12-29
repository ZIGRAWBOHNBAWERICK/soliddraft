//! `soliddraft step-check` takes one STEP file through what a person does with it: it opens
//! the file, draws it, asks how far it is from exact, exports it, saves it, opens it again
//! and drills a hole. It only measures. `ci/step_score.py` judges what it prints, beside a
//! second reader of the same file, so no answer here is its own witness.
//!
//! Every line is one JSON object with its `stage`, the seconds since the start and the peak
//! memory so far, and is written at once. A file that ends the process still says how far it got.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use glam::Vec3;
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::{DisplayMesh, Document, PickEntry, Selection};
use soliddraft_app::geometry_message::refusal;
use soliddraft_app::import::{Preview, Review, commit_in};
use soliddraft_app::startup::kernel;
use soliddraft_app::state::AppState;
use soliddraft_assembly::StepImport;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_kernel_api::{BodyAccuracy, BodyId, BodyKind, FaceId, ImportFormat, Interrupt, SurfaceKind};
use soliddraft_model::FeatureStatus;

pub const USAGE: &str = "\
usage: soliddraft step-check <file.step> --out <new folder> [--no-hole]

Opens a STEP file as the app does, draws it, measures it, exports it, saves it, opens the
saved file again and drills one hole in each part. Prints one JSON line per stage. The files
it writes stay in the folder. ci/step_score.py reads both.
";

/// Triangles this much turned from their neighbour on one face lie folded back on it.
const FOLDED: f32 = -0.5;
/// How many faces, and triangles of each, are tried for the hole's place.
const TRIED_FACES: usize = 12;
const TRIED_SPOTS: usize = 40;
/// The most reasons named for a body's missing faces.
const LISTED: usize = 12;

struct Log(Instant);

impl Log {
    fn say(&self, stage: &str, mut facts: Value) {
        facts["stage"] = stage.into();
        facts["seconds"] = self.0.elapsed().as_secs_f64().into();
        facts["peak_mb"] = json!(peak_mb());
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{facts}");
        let _ = out.flush();
    }
}

/// The most memory the process has held, where the system tells.
fn peak_mb() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find_map(|line| line.strip_prefix("VmHWM:"))?;
    Some(line.trim().trim_end_matches("kB").trim().parse::<f64>().ok()? / 1024.0)
}

pub fn run(args: &[String]) -> ExitCode {
    // RUST_LOG=warn says why a body is not exact, among other things.
    let _ = env_logger::try_init();
    let mut hole = true;
    let mut out = None;
    let mut file = None;
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--no-hole" => hole = false,
            "--out" => out = words.next().map(PathBuf::from),
            _ => file = Some(PathBuf::from(word)),
        }
    }
    let (Some(file), Some(out)) = (file, out) else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    if let Err(error) = std::fs::create_dir(&out) {
        eprintln!("step-check: {}: {error}", out.display());
        return ExitCode::from(2);
    }
    let log = Log(Instant::now());
    match check(&log, &file, &out, hole) {
        Ok(()) => log.say("done", json!({})),
        Err(why) => log.say("refused", json!({ "why": why })),
    }
    ExitCode::SUCCESS
}

fn check(log: &Log, file: &Path, out: &Path, hole: bool) -> Result<(), String> {
    let source = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut state = AppState::new(Document::new("Part1", kernel()));
    // The window's own steps: File > Open reads the file, and builds a part or an assembly. It can
    // be cancelled, so there it has no limit on its work, as an export has none; the rest keeps the app's limits.
    let window = Interrupt::new();
    let read = window.run(|| StepImport::read(state.doc.kernel().clone(), &source))?;
    log.say("read", json!({}));
    match read {
        None => {
            let preview = window.run(|| Preview::from_source(&state.doc, &name, source, ImportFormat::Step))?;
            log.say("proposed", json!({}));
            window.run(|| commit_in(&mut state, &preview, &Review::default())).map_err(String::from)?;
            // What a file holds beside the bodies that opened, as the import report tells it.
            let problems: Vec<_> = state.import_refusals.iter().map(|refusal| refusal.reason.clone()).collect();
            let (solids, surfaces) = held(&state.doc);
            log.say(
                "opened",
                json!({ "kind": "part", "parts": 1, "occurrences": 1, "problems": problems,
                        "solids": solids, "surfaces": surfaces }),
            );
            part(log, &mut state, 0, &out.join("part-0"), hole);
        }
        Some(import) => {
            let root = out.join("assembly.dwasm");
            let (root, made) = window.run(|| import.write(file, &root, false))?;
            tool(&mut state, "open", &json!({ "path": root }))?;
            log.say(
                "opened",
                json!({ "kind": "assembly", "parts": made.parts, "occurrences": made.occurrences,
                        "problems": made.problems, "surfaces": made.surfaces }),
            );
            whole(log, &mut state, &root, out);
            for (index, path) in part_files(out)?.iter().enumerate() {
                let folder = out.join(format!("part-{index}"));
                match opened(path) {
                    Ok(mut state) => part(log, &mut state, index, &folder, hole),
                    Err(why) => log.say("part-refused", json!({ "part": index, "why": why })),
                }
            }
        }
    }
    Ok(())
}

/// Every part file below `folder`, in name order.
fn part_files(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "dwprt") {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// A saved part opened as another session would: with a kernel that has read nothing yet.
fn opened(path: &Path) -> Result<AppState, String> {
    let model = soliddraft_model::Document::open(path, kernel()).map_err(refusal)?;
    Ok(AppState::new(Document::from_model(model)))
}

fn tool(state: &mut AppState, name: &str, input: &Value) -> Result<Value, String> {
    let mut host = AppTools { state };
    let said = call_checked(&mut host, name, input.clone(), &Caller::Mcp { client: "step-check".into() });
    if said.is_error { Err(said.content) } else { Ok(serde_json::from_str(&said.content).unwrap_or(Value::Null)) }
}

/// An export as the window does it: it can be cancelled there, so it has no limit on its work.
fn export(state: &mut AppState, name: &str, input: &Value) -> Result<Value, String> {
    Interrupt::new().run(|| tool(state, name, input))
}

fn answer(result: Result<Value, String>) -> Value {
    result.map_or_else(|why| json!({ "refused": why }), |_| json!({ "ok": true }))
}

/// The assembly as one thing: its placed volume, before and after a save and in a STEP file.
fn whole(log: &Log, state: &mut AppState, root: &Path, out: &Path) {
    let mass = |state: &mut AppState| {
        tool(state, "assembly_mass_properties", &json!({})).unwrap_or_else(|why| json!({ "refused": why }))
    };
    let before = mass(state);
    let exported = answer(export(state, "assembly_export_step", &json!({ "path": out.join("whole.step") })));
    let mut again = AppState::new(Document::new("Part1", kernel()));
    let reopened = match tool(&mut again, "open", &json!({ "path": root })) {
        Ok(_) => mass(&mut again),
        Err(why) => json!({ "refused": why }),
    };
    log.say("whole", json!({ "mass": before, "exported": exported, "reopened": reopened }));
}

fn part(log: &Log, state: &mut AppState, index: usize, folder: &Path, hole: bool) {
    if let Err(error) = std::fs::create_dir(folder) {
        return log.say("part-refused", json!({ "part": index, "why": error.to_string() }));
    }
    let name = state.doc.name.clone();
    log.say("drawn", json!({ "part": index, "bodies": drawn(&state.doc) }));
    log.say(
        "measured",
        json!({ "part": index, "name": name, "bodies": measured(&state.doc), "failed": failed(&state.doc) }),
    );
    let exported = answer(export(state, "export_step", &json!({ "path": folder.join("part.step") })));
    log.say("exported", json!({ "part": index, "answer": exported }));
    log.say("reopened", again(state, index, &folder.join("part.dwprt")));
    if !hole {
        return;
    }
    let Some(spot) = Spot::find(&state.doc) else {
        return log.say("hole", json!({ "part": index, "flat": flat_faces(&state.doc), "place": null }));
    };
    // A click on the face makes its body the one the hole goes into.
    state.doc.target_selection(Some(Selection::Face(spot.id)));
    let asked = json!({ "face": spot.face, "points": [spot.at], "diameter": spot.diameter, "depth": spot.diameter });
    let answered = answer(tool(state, "hole", &asked));
    let made = answered["ok"] == true;
    log.say(
        "hole",
        json!({ "part": index, "flat": flat_faces(&state.doc), "place": asked, "into": spot.into, "body": spot.body,
                "answer": answered, "bodies": if made { measured(&state.doc) } else { Value::Null },
                "drawn": if made { drawn(&state.doc) } else { Value::Null }, "failed": failed(&state.doc) }),
    );
    if made {
        let exported = answer(export(state, "export_step", &json!({ "path": folder.join("hole.step") })));
        log.say("hole-exported", json!({ "part": index, "answer": exported }));
        log.say("hole-reopened", again(state, index, &folder.join("hole.dwprt")));
    }
}

/// Saves the part, opens the file in a new session and measures and draws that.
fn again(state: &mut AppState, index: usize, path: &Path) -> Value {
    let saved = match tool(state, "save", &json!({ "path": path })) {
        Ok(saved) => saved,
        Err(why) => return json!({ "part": index, "refused": format!("save: {why}") }),
    };
    match opened(path) {
        Ok(again) => json!({ "part": index, "warning": saved["warning"], "bodies": measured(&again.doc),
                             "drawn": drawn(&again.doc), "failed": failed(&again.doc) }),
        Err(why) => json!({ "part": index, "refused": format!("open: {why}") }),
    }
}

/// How many solids and surface bodies the part holds.
fn held(doc: &Document) -> (usize, usize) {
    let bodies = doc.model().live_bodies();
    let solid = |body: BodyId| doc.kernel().body_kind(body).is_ok_and(|kind| kind == BodyKind::Solid);
    let solids = bodies.iter().filter(|(_, body)| solid(*body)).count();
    (solids, bodies.len() - solids)
}

fn failed(doc: &Document) -> Vec<String> {
    let bad = |status: &FeatureStatus| {
        matches!(status, FeatureStatus::Failed(_) | FeatureStatus::Blocked(_) | FeatureStatus::RepairNeeded(_))
    };
    doc.model().statuses().iter().filter(|(_, s)| bad(s)).map(|(id, status)| format!("{id:?}: {status:?}")).collect()
}

fn flat_faces(doc: &Document) -> usize {
    doc.faces.iter().filter(|f| f.surface == SurfaceKind::Plane).count()
}

/// Each body's kind, size and stated distance from exact.
fn measured(doc: &Document) -> Value {
    let kernel = doc.kernel();
    let bodies = doc.model().live_bodies().into_iter().map(|(key, body)| {
        let mut facts = json!({ "body": key });
        match kernel.topology(body) {
            Ok(topology) => {
                facts["faces"] = topology.faces.len().into();
                facts["edges"] = topology.edges.len().into();
                facts["box"] = json!([topology.bbox.min, topology.bbox.max]);
            }
            Err(error) => facts["unread"] = refusal(error).into(),
        }
        facts["solid"] = json!(kernel.body_kind(body).ok().map(|kind| kind == BodyKind::Solid));
        match kernel.mass_properties(body) {
            Ok(mass) => {
                facts["estimate"] = mass.volume.estimate().is_some().into();
                // The mark goes out beside the number, on the line above.
                facts["volume"] = mass.volume.without_mark().into();
                facts["area"] = mass.area.into();
                facts["centre"] = json!(mass.centroid);
                facts["inertia"] = json!(mass.inertia);
            }
            Err(error) => facts["unmeasured"] = refusal(error).into(),
        }
        facts["tolerance"] = tolerance(doc, body);
        facts
    });
    bodies.collect()
}

/// What Precision says of a body: exact, or the widest gap found between its faces.
fn tolerance(doc: &Document, body: BodyId) -> Value {
    match doc.kernel().body_accuracy(body) {
        Ok(BodyAccuracy::Exact) => return json!({ "exact": true }),
        Ok(_) => {}
        Err(error) => return json!({ "refused": refusal(error) }),
    }
    match doc.kernel().edge_gaps(body) {
        Ok(gaps) => {
            let unmeasured = gaps.iter().filter(|gap| gap.gap_mm.is_none()).count();
            let widest = gaps.iter().filter_map(|gap| gap.gap_mm).max_by(f64::total_cmp);
            let mut beside: BTreeMap<String, usize> = BTreeMap::new();
            if let Ok(topology) = doc.kernel().topology(body) {
                for gap in gaps.iter().filter(|gap| gap.gap_mm.is_none()) {
                    let faces = topology.edge(gap.edge).map(|edge| edge.faces.clone()).unwrap_or_default();
                    let kinds = faces.iter().filter_map(|f| topology.face(*f)).map(|f| format!("{:?}", f.surface));
                    *beside.entry(kinds.collect::<Vec<_>>().join(" and ")).or_default() += 1;
                }
            }
            json!({ "exact": false, "edges": gaps.len(), "unmeasured": unmeasured, "unmeasured_beside": beside,
                    "widest_mm": widest })
        }
        Err(error) => json!({ "exact": false, "refused": refusal(error) }),
    }
}

/// The mesh the window draws of each body, checked as triangles.
fn drawn(doc: &Document) -> Value {
    let kernel = doc.kernel();
    let bodies = doc.model().live_bodies().into_iter().map(|(key, body)| {
        let mut facts = json!({ "body": key });
        let Some(mesh) = doc.meshes.get(&body) else {
            facts["missing"] = true.into();
            return facts;
        };
        let faces: HashSet<FaceId> = (0..mesh.triangle_count()).filter_map(|t| face_of(doc, mesh, t)).collect();
        let missing = kernel.undrawn_faces(body).unwrap_or_default();
        let empty: HashSet<FaceId> = missing.iter().filter(|face| face.empty).map(|face| face.face).collect();
        if let Ok(topology) = kernel.topology(body) {
            let left_out = topology.faces.iter().filter(|f| !faces.contains(&f.id) && !empty.contains(&f.id));
            // Faces of the file the body could not take are none of its own.
            let unread = missing.iter().filter(|face| !face.empty && topology.face(face.face).is_none());
            facts["left_out"] = (left_out.count() + unread.count()).into();
            // Why, by the kind of surface: the same reason on many faces is one line.
            let mut why: BTreeMap<String, usize> = BTreeMap::new();
            for face in missing.iter().filter(|face| !face.empty) {
                let kind = topology.face(face.face).map(|f| format!("{:?}", f.surface)).unwrap_or_default();
                *why.entry(format!("{kind}: {}", face.why)).or_default() += 1;
            }
            facts["left_out_why"] = why.into_iter().take(LISTED).collect::<BTreeMap<_, _>>().into_iter().collect();
        }
        let surface = Surface::of(mesh);
        facts["triangles"] = mesh.triangle_count().into();
        facts["open_edges"] = surface.open_edges.into();
        facts["folded"] = surface.folded.into();
        facts["turned"] = surface.turned.into();
        facts["turned_area"] = surface.turned_area.into();
        facts["volume"] = surface.volume.into();
        facts["area"] = surface.area.into();
        facts["box"] = json!(surface.reach.map(|corner| corner.to_array()));
        facts
    });
    bodies.collect()
}

fn face_of(doc: &Document, mesh: &DisplayMesh, triangle: usize) -> Option<FaceId> {
    let pick = *mesh.face_picks.get(*mesh.indices.get(triangle * 3)? as usize)?;
    match doc.pick(pick)? {
        PickEntry::Face(_, face) => Some(face),
        _ => None,
    }
}

/// What the triangles say on their own.
#[derive(Debug, Default, PartialEq)]
struct Surface {
    /// Sides that no other triangle runs along the other way.
    open_edges: usize,
    /// Pairs of neighbours on one face, one turned back over the other.
    folded: usize,
    /// Triangles that face against the surface they were drawn from.
    turned: usize,
    /// Of those triangles.
    turned_area: f64,
    volume: f64,
    area: f64,
    /// The lowest and highest corner.
    reach: [Vec3; 2],
}

impl Surface {
    fn of(mesh: &DisplayMesh) -> Self {
        let mut corner: HashMap<[u32; 3], u32> = HashMap::new();
        let mut sides: BTreeMap<(u32, u32), Vec<(bool, usize)>> = BTreeMap::new();
        let mut normals = Vec::with_capacity(mesh.triangle_count());
        let mut found = Surface { reach: [Vec3::INFINITY, Vec3::NEG_INFINITY], ..Surface::default() };
        let origin = mesh.positions.first().map_or(glam::DVec3::ZERO, |p| p.as_dvec3());
        for (t, triangle) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
            let points = triangle.map(|i| mesh.positions[i as usize]);
            found.reach = points.iter().fold(found.reach, |[low, high], p| [low.min(*p), high.max(*p)]);
            let [a, b, c] = points.map(|p| p.as_dvec3() - origin);
            let cross = (b - a).cross(c - a);
            found.volume += a.dot(b.cross(c)) / 6.0;
            found.area += cross.length() / 2.0;
            // A needle's direction is rounding: its height is lost in the coordinates.
            let longest = (b - a).length().max((c - b).length()).max((a - c).length());
            let reach = points.iter().map(|p| p.abs().max_element()).fold(0.0_f32, f32::max);
            let clear = cross.length() > longest * f64::from(reach * f32::EPSILON) * 16.0;
            let normal = cross.normalize_or_zero().as_vec3();
            normals.push(clear.then_some(normal));
            let shaded: Vec3 = triangle.iter().map(|i| mesh.normals[*i as usize]).sum();
            if clear && normal.dot(shaded.normalize_or_zero()) < FOLDED {
                found.turned += 1;
                found.turned_area += cross.length() / 2.0;
            }
            // Corners are apart in the mesh and the same number where faces meet.
            let at = points.map(|p| p.to_array().map(|v| if v == 0.0 { 0 } else { v.to_bits() }));
            let mut ids = [0; 3];
            for (id, key) in ids.iter_mut().zip(at) {
                let fresh = corner.len() as u32;
                *id = *corner.entry(key).or_insert(fresh);
            }
            for (from, to) in [(ids[0], ids[1]), (ids[1], ids[2]), (ids[2], ids[0])] {
                if from != to {
                    sides.entry((from.min(to), from.max(to))).or_default().push((from < to, t));
                }
            }
        }
        let face = |t: usize| mesh.face_picks.get(mesh.indices[t * 3] as usize);
        for uses in sides.values() {
            let forward = uses.iter().filter(|(forward, _)| *forward).count();
            found.open_edges += forward.abs_diff(uses.len() - forward);
            if let [(_, a), (_, b)] = uses[..]
                && face(a) == face(b)
                && let (Some(a), Some(b)) = (normals[a], normals[b])
                && a.dot(b) < FOLDED
            {
                found.folded += 1;
            }
        }
        found
    }
}

/// Where the hole goes: the roomiest place found on a flat face.
struct Spot {
    body: u32,
    id: FaceId,
    face: String,
    at: [f64; 3],
    /// Against the face's outward normal.
    into: [f64; 3],
    diameter: f64,
}

impl Spot {
    fn find(doc: &Document) -> Option<Self> {
        let bodies = doc.model().live_bodies();
        let spots = bodies.into_iter().filter_map(|(key, body)| Self::on(doc, key, body));
        spots.max_by(|a, b| a.diameter.total_cmp(&b.diameter))
    }

    fn on(doc: &Document, key: u32, body: BodyId) -> Option<Self> {
        let mesh = doc.meshes.get(&body)?;
        if doc.kernel().body_kind(body).ok()? != BodyKind::Solid {
            return None;
        }
        let topology = doc.kernel().topology(body).ok()?;
        let mut flat: Vec<_> = topology.faces.iter().filter(|f| f.surface == SurfaceKind::Plane).collect();
        flat.sort_by(|a, b| b.area.total_cmp(&a.area));
        let mut triangles: HashMap<FaceId, Vec<[Vec3; 3]>> = HashMap::new();
        for (t, triangle) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
            if let Some(face) = face_of(doc, mesh, t) {
                triangles.entry(face).or_default().push(triangle.map(|i| mesh.positions[i as usize]));
            }
        }
        let mut best: Option<Spot> = None;
        for face in flat.into_iter().take(TRIED_FACES) {
            let (Some(normal), Some(triangles)) = (face.normal, triangles.get(&face.id)) else { continue };
            let Some(label) = name_of(doc, face.id) else { continue };
            let rim: Vec<(Vec3, Vec3)> = mesh
                .edges
                .iter()
                .filter(|edge| match doc.pick(edge.pick) {
                    Some(PickEntry::Edge(_, id)) => face.edges.contains(&id),
                    _ => false,
                })
                .flat_map(|edge| edge.segments.as_chunks::<2>().0.iter().map(|[a, b]| (*a, *b)))
                .collect();
            if rim.is_empty() {
                continue;
            }
            let mut triangles: Vec<_> =
                triangles.iter().map(|t| ((t[1] - t[0]).cross(t[2] - t[0]).length(), t)).collect();
            triangles.sort_by(|a, b| b.0.total_cmp(&a.0));
            for (_, [a, b, c]) in triangles.into_iter().take(TRIED_SPOTS) {
                let middle = (*a + *b + *c) / 3.0;
                let room = rim.iter().map(|side| apart(middle, *side)).fold(f32::INFINITY, f32::min);
                // Clear of the rim by a quarter of the hole.
                let diameter = two_digits(f64::from(room) * 4.0 / 3.0);
                if diameter <= best.as_ref().map_or(0.0, |spot| spot.diameter) {
                    continue;
                }
                // Onto the plane itself: the triangle's corners are rounded.
                let (p, n, c) = (middle.as_dvec3(), normal, face.centroid);
                let off = (p.x - c.x) * n.x + (p.y - c.y) * n.y + (p.z - c.z) * n.z;
                best = Some(Spot {
                    body: key,
                    id: face.id,
                    face: label.clone(),
                    at: [p.x - off * n.x, p.y - off * n.y, p.z - off * n.z],
                    into: [-n.x, -n.y, -n.z],
                    diameter,
                });
            }
        }
        best
    }
}

/// A face's name as the commands take it: its feature's, its own, and which piece it is where
/// a feature cut it in several.
fn name_of(doc: &Document, id: FaceId) -> Option<String> {
    let face = doc.named_face(id)?;
    let feature = doc.features.iter().find(|f| f.id == face.feature)?;
    let pieces: Vec<_> = doc.faces.iter().filter(|f| f.feature == face.feature && f.label == face.label).collect();
    let piece = pieces.iter().position(|f| f.id == id)? + 1;
    let which = if pieces.len() > 1 { format!(" ({piece})") } else { String::new() };
    Some(format!("{} · {}{which}", feature.name, face.label))
}

/// The distance from `p` to the segment.
fn apart(p: Vec3, (a, b): (Vec3, Vec3)) -> f32 {
    let along = b - a;
    let t = ((p - a).dot(along) / along.length_squared().max(f32::MIN_POSITIVE)).clamp(0.0, 1.0);
    p.distance(a + along * t)
}

/// `value` cut to two digits, as a drill has.
fn two_digits(value: f64) -> f64 {
    if value.is_nan() || value <= 0.0 || value.is_infinite() {
        return 0.0;
    }
    let place = 10_f64.powf(value.log10().floor() - 1.0);
    // Through text, so 0.3 is written 0.3.
    format!("{:.6}", (value / place).floor() * place).parse().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit cube, two triangles and one pick id a side, as the window holds it.
    fn cube() -> DisplayMesh {
        let mut mesh = DisplayMesh::default();
        for axis in 0..3 {
            for (side, turn) in [(1.0, false), (0.0, true)] {
                let at = |u: f32, v: f32| {
                    let mut p = [0.0; 3];
                    (p[axis], p[(axis + 1) % 3], p[(axis + 2) % 3]) = (side, u, v);
                    Vec3::from(p)
                };
                let mut normal = [0.0; 3];
                normal[axis] = if turn { -1.0 } else { 1.0 };
                let mut corners = [at(0.0, 0.0), at(1.0, 0.0), at(1.0, 1.0), at(0.0, 0.0), at(1.0, 1.0), at(0.0, 1.0)];
                if turn {
                    corners.reverse();
                }
                let pick = 1 + 2 * axis as u32 + u32::from(turn);
                for corner in corners {
                    mesh.indices.push(mesh.positions.len() as u32);
                    mesh.positions.push(corner);
                    mesh.normals.push(Vec3::from(normal));
                    mesh.face_picks.push(pick);
                }
            }
        }
        mesh
    }

    #[test]
    fn a_whole_cube_is_closed_and_flat() {
        let found = Surface::of(&cube());
        assert_eq!((found.open_edges, found.folded, found.turned), (0, 0, 0), "{found:?}");
        assert!((found.volume - 1.0).abs() < 1e-9 && (found.area - 6.0).abs() < 1e-9, "{found:?}");
    }

    #[test]
    fn a_face_left_out_leaves_its_four_sides_open() {
        let mut mesh = cube();
        mesh.indices.truncate(30);
        assert_eq!(Surface::of(&mesh).open_edges, 4);
    }

    #[test]
    fn a_face_folded_over_itself_is_seen() {
        let mut mesh = cube();
        // The first side's second triangle folds back over the first.
        mesh.positions[5] = Vec3::new(1.0, 0.9, 0.1);
        let found = Surface::of(&mesh);
        assert!(found.folded > 0 && found.turned > 0, "{found:?}");
    }

    #[test]
    fn a_drill_has_two_digits() {
        assert_eq!([0.0317, 4.56, 123.0, 0.3].map(two_digits), [0.031, 4.5, 120.0, 0.3]);
        assert_eq!(two_digits(f64::INFINITY), 0.0);
    }
}
