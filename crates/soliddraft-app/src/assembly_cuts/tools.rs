//! The cut tools. MCP clients and scripts call them by name; the assistant reaches them
//! through `assembly_parts` ([`crate::part_ops::tools`]), which gives the `cut` object here.

use serde::Deserialize;
use serde_json::{Value, json};
use soliddraft_assembly::{
    CutKind, CutProfile, CutScope, CutStart, LastHole, NewCut, OccurrencePath, SharedParts, hole_sizes,
};
use soliddraft_assistant::tools::schema::{array, boolean, integer, number, object, one_of, optional, string};
use soliddraft_model::hole_wizard::HoleFit;

use super::{Request, make, write, written_words};
use crate::part_ops::tools::{Card, CardRows, compared, label_of, labels_of};
use crate::state::AppState;

pub(crate) const NAMES: [&str; 5] =
    ["assembly_hole_series", "assembly_cut", "assembly_delete_cut", "assembly_suppress_cut", "assembly_write_holes"];

fn point() -> Value {
    array(number("mm"), "[x, y, z] in the assembly, on a flat face of that part")
}

fn start() -> Vec<(&'static str, Value)> {
    vec![
        ("path", optional(string("The part the cut starts on, such as \"2\"; needed for a new cut"))),
        ("point", optional(point())),
        (
            "parts",
            optional(array(
                string("A part's path"),
                "The parts to cut; every part shown that it reaches when left out",
            )),
        ),
        ("configurations", optional(one_of(&["this", "all"], "New cut: this assembly configuration (default) or all"))),
        ("cut_id", optional(integer("A cut's id from model_summary, to change it"))),
    ]
}

fn elsewhere() -> Value {
    one_of(
        &["new_configuration", "write_anyway", "save_copy"],
        "For a part another assembly uses; new_configuration when left out",
    )
}

pub(crate) fn hole_params() -> Vec<(&'static str, Value)> {
    let mut params = start();
    params.extend([
        ("size", optional(one_of(&hole_sizes(), "The screw; needed for a new series"))),
        ("fit", optional(one_of(&["close", "normal", "loose"], "ISO 273 fine, medium (default) or coarse"))),
        ("last", optional(one_of(&["tapped", "clearance"], "What the last part gets; tapped when left out"))),
        ("class", optional(string("Thread class of the tapped hole; 6H when left out"))),
        ("depth", optional(number("Depth of the tapped hole in mm; through the last part when left out"))),
        ("into", optional(one_of(&["assembly", "parts"], "Where the holes go; needed for a new series"))),
        ("used_elsewhere", optional(elsewhere())),
    ]);
    params
}

pub(crate) fn cut_params() -> Vec<(&'static str, Value)> {
    let mut params = start();
    params.extend([
        ("diameter", optional(number("Round cut: diameter in mm"))),
        ("width", optional(number("Rectangular cut: width in mm"))),
        ("height", optional(number("Rectangular cut: height in mm"))),
        ("depth", optional(number("mm from the start face; through everything when left out"))),
    ]);
    params
}

pub(crate) fn delete_params() -> Vec<(&'static str, Value)> {
    vec![("cut_id", integer("The cut's id, from model_summary"))]
}

pub(crate) fn suppress_params() -> Vec<(&'static str, Value)> {
    vec![("cut_id", integer("The cut's id")), ("suppressed", boolean("Leave it out, or put it back"))]
}

pub(crate) fn write_params() -> Vec<(&'static str, Value)> {
    vec![("cut_id", integer("The hole series' id")), ("used_elsewhere", optional(elsewhere()))]
}

/// The assistant's `cut` object: every field the five take.
pub(crate) fn fields() -> Value {
    let mut all = hole_params();
    for (name, schema) in cut_params().into_iter().chain(suppress_params()) {
        if !all.iter().any(|(taken, _)| *taken == name) {
            all.push((name, optional(schema)));
        }
    }
    object(&all)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Input {
    path: Option<String>,
    point: Option<[f64; 3]>,
    parts: Option<Vec<String>>,
    configurations: Option<String>,
    cut_id: Option<u32>,
    size: Option<String>,
    fit: Option<HoleFit>,
    last: Option<LastHole>,
    class: Option<String>,
    depth: Option<f64>,
    into: Option<String>,
    used_elsewhere: Option<String>,
    diameter: Option<f64>,
    width: Option<f64>,
    height: Option<f64>,
    suppressed: Option<bool>,
}

fn read(input: &Value) -> Result<Input, String> {
    // The assistant's strict schema gives null for what it leaves out.
    let mut input = input.clone();
    if let Some(fields) = input.as_object_mut() {
        fields.retain(|_, v| !v.is_null());
    }
    serde_json::from_value(input).map_err(|e| format!("bad input: {e}"))
}

fn path(text: &str) -> Result<OccurrencePath, String> {
    text.parse().map_err(|e| format!("{text}: {e}"))
}

fn shared(choice: Option<&str>) -> Result<SharedParts, String> {
    match choice {
        None | Some("new_configuration") => Ok(SharedParts::NewConfiguration),
        Some("write_anyway") => Ok(SharedParts::WriteAnyway),
        Some("save_copy") => Ok(SharedParts::SaveCopy),
        Some(other) => Err(format!("{other} is not new_configuration, write_anyway or save_copy")),
    }
}

/// The cut a hole series or plain cut call asks for. What a change leaves out stays.
fn request(state: &mut AppState, holes: bool, input: &Value) -> Result<Request, String> {
    let input = read(input)?;
    crate::assembly::refresh(state);
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    s.doc.finish_loading();
    let old = match input.cut_id {
        Some(id) => {
            let cut = s.doc.assembly().cut(id).ok_or(format!("the assembly has no cut {id}"))?;
            if cut.is_holes() != holes {
                return Err(format!("{} is not {}", cut.name, if holes { "a hole series" } else { "a plain cut" }));
            }
            Some(cut.clone())
        }
        None => None,
    };
    let start = match (&input.path, input.point, &old) {
        (Some(at), Some(point), _) => s.doc.cut_start_at(&path(at)?, point.into())?,
        (None, None, Some(old)) => old.start.clone(),
        _ => return Err("path and point say where the cut starts".into()),
    };
    let old_kind = old.as_ref().map(|c| &c.kind);
    let kind = if holes {
        let (size, fit, last, class, depth) = match old_kind {
            Some(CutKind::HoleSeries { size, fit, last, class, depth }) => {
                (Some(size.clone()), *fit, *last, class.clone(), *depth)
            }
            _ => Default::default(),
        };
        CutKind::HoleSeries {
            size: input.size.or(size).ok_or("size names the screw, such as M6")?,
            fit: input.fit.unwrap_or(fit),
            last: input.last.unwrap_or(last),
            class: input.class.or(class),
            depth: input.depth.or(depth),
        }
    } else {
        let (profile, depth) = match old_kind {
            Some(CutKind::Cut { profile, depth }) => (Some(*profile), *depth),
            _ => (None, None),
        };
        let profile = match (input.diameter, input.width, input.height) {
            (Some(diameter), None, None) => CutProfile::Circle { diameter },
            (None, Some(width), Some(height)) => CutProfile::Rectangle { width, height },
            (None, None, None) => profile.ok_or("give diameter, or width and height")?,
            _ => return Err("give diameter, or width and height".into()),
        };
        CutKind::Cut { profile, depth: input.depth.or(depth) }
    };
    let mut hidden = Vec::new();
    let parts = match (&input.parts, &old) {
        (Some(parts), _) => parts.iter().map(|p| path(p)).collect::<Result<Vec<_>, _>>()?,
        (None, Some(old)) => old.parts.clone(),
        (None, None) => {
            let (out, shown): (Vec<_>, Vec<_>) = s.doc.parts_reached(&start, &kind).into_iter().partition(|r| r.hidden);
            hidden.extend(out.into_iter().map(|r| r.path));
            shown.into_iter().map(|r| r.path).collect()
        }
    };
    let into_parts = match input.into.as_deref() {
        Some("parts") if holes => true,
        Some("assembly") => false,
        None if !holes => false,
        None if old.is_some() => old.as_ref().is_some_and(|c| c.written.is_some()),
        _ => return Err("into is assembly or parts".into()),
    };
    let scope = match input.configurations.as_deref() {
        None | Some("this") => CutScope::ThisConfiguration,
        Some("all") => CutScope::AllConfigurations,
        Some(other) => return Err(format!("{other} is not this or all")),
    };
    let cut = NewCut { name: old.as_ref().map(|c| c.name.clone()), start, kind, parts };
    let shared = shared(input.used_elsewhere.as_deref())?;
    Ok(Request { id: input.cut_id, cut, scope, into_parts, shared, hidden })
}

fn id_of(input: &Value) -> Result<u32, String> {
    read(input)?.cut_id.ok_or_else(|| "cut_id names the cut".into())
}

pub(crate) fn execute(state: &mut AppState, name: &str, input: &Value) -> Result<Value, String> {
    if state.assembly.session.is_none() {
        return Err("no assembly is open".into());
    }
    let session = |state: &mut AppState| -> Result<_, String> {
        crate::assembly::refresh(state);
        state.assembly.session.as_mut().map(|_| ()).ok_or_else(|| "no assembly is open".into())
    };
    let mut answer = match name {
        "assembly_hole_series" | "assembly_cut" => {
            let request = request(state, name == "assembly_hole_series", input)?;
            let hidden = request.hidden.clone();
            let made = make(state, request)?;
            let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
            let states = s.doc.cut_states().iter().filter(|c| c.cut == made.id);
            let parts: Vec<_> = states.map(super::spoken).collect();
            let mut answer = json!({ "cut_id": made.id, "parts": parts });
            if made.into_parts || !made.files.files.is_empty() {
                answer["files"] = json!(made.files.files);
                answer["notes"] = json!(made.files.notes);
            }
            if !hidden.is_empty() {
                answer["hidden_parts_not_cut"] = json!(hidden);
            }
            if let Some(why) = &made.kept {
                answer["kept_in_assembly"] = json!(why);
            }
            answer
        }
        "assembly_delete_cut" => {
            let id = id_of(input)?;
            session(state)?;
            let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
            s.doc.delete_cut(id).map_err(crate::part_ops::refusal_words)?;
            s.doc.finish_loading();
            json!({ "deleted": id })
        }
        "assembly_suppress_cut" => {
            let id = id_of(input)?;
            let suppressed = read(input)?.suppressed.ok_or("suppressed is true or false")?;
            session(state)?;
            let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
            let done = s.doc.set_cut_suppressed(id, suppressed).map_err(crate::part_ops::refusal_words)?;
            s.doc.finish_loading();
            json!({ "cut_id": id, "suppressed": suppressed, "files": done.files, "notes": done.notes })
        }
        _ => {
            let input = read(input)?;
            let id = input.cut_id.ok_or("cut_id names the hole series")?;
            let done = write(state, id, shared(input.used_elsewhere.as_deref())?)?;
            json!({ "cut_id": id, "files": done.files, "notes": done.notes, "said": written_words(&done) })
        }
    };
    answer["assembly"] = crate::assembly::tools::summary(state).unwrap_or_default();
    Ok(answer)
}

/// What the card says an assistant's call will do, after checking that it can.
pub(crate) fn card(state: &mut AppState, name: &str, input: &Value) -> Result<Card, String> {
    let cut_of = |state: &AppState, id: u32| {
        let s = state.assembly.session.as_ref();
        let cut = s.and_then(|s| s.doc.assembly().cut(id));
        cut.cloned().ok_or(format!("the assembly has no cut {id}"))
    };
    let cut_name = |state: &AppState, id: u32| cut_of(state, id).map(|c| c.name);
    match name {
        "assembly_delete_cut" => {
            let cut = cut_of(state, id_of(input)?)?;
            let written = cut.written.is_some();
            let mut rows = cut_rows(state, &cut.start, &cut.kind, &cut.parts, written);
            if written {
                rows.push(("Holes in the part files".into(), "Stay there".into()));
            }
            Ok((format!("Delete {}", cut.name), rows))
        }
        "assembly_suppress_cut" => {
            let word = if read(input)?.suppressed == Some(false) { "Unsuppress" } else { "Suppress" };
            Ok((format!("{word} {}", cut_name(state, id_of(input)?)?), Vec::new()))
        }
        "assembly_write_holes" => {
            let id = id_of(input)?;
            let title = format!("Write {} into its part files", cut_name(state, id)?);
            let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
            let plan = s.doc.plan_holes_write(id).map_err(crate::part_ops::refusal_words)?;
            let shared = shared(read(input)?.used_elsewhere.as_deref())?;
            Ok((title, file_rows(&plan, shared)))
        }
        _ => {
            let holes = name == "assembly_hole_series";
            let Request { id, cut, scope, into_parts, shared, hidden } = request(state, holes, input)?;
            let NewCut { name: _, start, kind, parts } = &cut;
            let what = match kind {
                CutKind::HoleSeries { size, .. } => format!("{size} hole series"),
                CutKind::Cut { profile: CutProfile::Circle { diameter }, .. } => format!("{diameter} mm round cut"),
                CutKind::Cut { profile: CutProfile::Rectangle { width, height }, .. } => {
                    format!("{width} x {height} mm cut")
                }
            };
            let old = id.map(|id| cut_of(state, id)).transpose()?;
            let verb = old.as_ref().map_or("Add a".into(), |old| format!("Change {} to a", old.name));
            let summary = format!("{verb} {what} through {} part(s)", parts.len());
            let was = old
                .as_ref()
                .map_or_else(Vec::new, |old| cut_rows(state, &old.start, &old.kind, &old.parts, old.written.is_some()));
            let mut rows = compared(was, cut_rows(state, start, kind, parts, into_parts));
            if !hidden.is_empty() {
                rows.push(("Hidden, not cut".into(), labels_of(state, &hidden)));
            }
            let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
            // A change leaves the cut in the configurations it is in.
            if old.is_none() && !s.doc.assembly().configurations.is_empty() {
                let which = match scope {
                    CutScope::ThisConfiguration => "This one; the others leave it out",
                    CutScope::AllConfigurations => "All",
                };
                rows.push(("Configurations".into(), which.into()));
            }
            if into_parts {
                let plan = s.doc.plan_holes(&cut).map_err(crate::part_ops::refusal_words)?;
                rows.extend(file_rows(&plan, shared));
            }
            Ok((summary, rows))
        }
    }
}

/// Everything a cut is made of.
fn cut_rows(
    state: &AppState,
    start: &CutStart,
    kind: &CutKind,
    parts: &[OccurrencePath],
    into_parts: bool,
) -> CardRows {
    // The face's normal and its other marks follow from the point on it.
    let CutStart { path, point, normal: _, x_dir: _, face: _ } = start;
    let [x, y, z] = point.map(|mm| (mm * 1000.0).round() / 1000.0 + 0.0);
    let mut rows = vec![("Starts on", format!("{}, at ({x}, {y}, {z}) in that part", label_of(state, path)))];
    match kind {
        CutKind::HoleSeries { size, fit, last, class, depth } => {
            rows.push(("Screw", format!("{size}, {} fit", fit.label().to_lowercase())));
            let hole = match last {
                LastHole::Tapped => format!("tapped {}", class.as_deref().unwrap_or("6H")),
                LastHole::Clearance => "clearance".into(),
            };
            let deep = depth.map_or("through".into(), |mm| format!("{mm} mm deep"));
            rows.push(("Last part", format!("{hole}, {deep}")));
        }
        CutKind::Cut { profile, depth } => {
            let shape = match profile {
                CutProfile::Circle { diameter } => format!("{diameter} mm round"),
                CutProfile::Rectangle { width, height } => format!("{width} x {height} mm"),
            };
            rows.push(("Cut", shape));
            rows.push(("Depth", depth.map_or("through everything".into(), |mm| format!("{mm} mm"))));
        }
    }
    rows.push(("Parts", labels_of(state, parts)));
    let into = if into_parts { "The part files, which are saved at once" } else { "This assembly" };
    rows.push(("Goes in", into.into()));
    rows.into_iter().map(|(what, said)| (what.to_owned(), said)).collect()
}

/// The part files a write changes, and what becomes of one that another assembly uses.
fn file_rows(plan: &soliddraft_assembly::WritePlan, shared: SharedParts) -> CardRows {
    let done = match shared {
        SharedParts::NewConfiguration => "gets a new configuration with the holes",
        SharedParts::WriteAnyway => "written, so the holes show there too",
        SharedParts::SaveCopy => "left as it is; the holes go in a copy",
    };
    let name = |p: &std::path::Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    plan.parts
        .iter()
        .map(|part| {
            let used: Vec<_> = part.used_by.iter().map(|p| name(p)).collect();
            let done = match part.held && shared != SharedParts::WriteAnyway {
                true => "left as it is; the holes go in a copy",
                false => done,
            };
            let what = if used.is_empty() {
                "written".to_owned()
            } else {
                format!("also used by {}; {done}", used.join(", "))
            };
            (name(&part.file), what)
        })
        .collect()
}

pub(crate) fn run(state: &mut AppState, name: &str, input: &Value) -> Option<Result<Value, String>> {
    NAMES.contains(&name).then(|| execute(state, name, input))
}
