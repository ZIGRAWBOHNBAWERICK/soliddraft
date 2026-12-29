//! The part operations as tools. An assistant's change waits on a card for the user to
//! apply, unless auto-apply is on; MCP clients and scripts run them at once.

use super::{With, components_of, refusal_words};
use crate::command_tools::ProposedCall;
use crate::state::AppState;
use crate::to_solid::AskedBy;
use serde::Deserialize;
use serde_json::{Value, json};
use soliddraft_assembly::{
    ComponentId, Direction, FaceSelector, MirrorAxis, MirrorChoice, MirrorPlane, OccurrencePath, PatternId,
    PatternRule, SolidsWanted,
};
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::schema::{
    array, boolean, integer, non_empty_array, number, object, one_of, optional, string,
};
use std::collections::BTreeMap;
use std::path::PathBuf;

const NAMES: [&str; 5] =
    ["assembly_parts", "assembly_replace", "assembly_mirror", "assembly_pattern", "assembly_delete_pattern"];
/// What `assembly_parts` does with its `cut` object ([`crate::assembly_cuts`]).
/// What `assembly_parts` does with its `timeline` object ([`crate::mates`]).
const TIMELINE_ACTION: &str = "timeline";
/// What `assembly_parts` does with its `screws` object ([`crate::screws`]).
const SCREWS_ACTION: &str = "screws";
const CUT_ACTIONS: [&str; 5] = ["hole_series", "cut", "delete_cut", "suppress_cut", "write_holes"];

fn vector(what: &str) -> Value {
    array(number("mm or a direction component"), what)
}

pub(crate) fn replace_params() -> Vec<(&'static str, Value)> {
    vec![
        ("path", string("The component's path, such as \"4\"")),
        ("with", string("The part or assembly file that takes its place")),
        ("every_copy", optional(boolean("Also every other component placing the same file"))),
    ]
}

pub(crate) fn mirror_params() -> Vec<(&'static str, Value)> {
    let face = object(&[
        ("path", string("The part occurrence's path")),
        ("face", string("The face's name, such as Boss-Extrude1 · End cap")),
    ]);
    let part = object(&[
        ("path", string("A component in paths, or a part inside an opposite-hand sub-assembly")),
        ("as", one_of(&["same", "opposite"], "The same file turned, or a new opposite-hand file")),
        (
            "flip",
            optional(one_of(
                &["x", "y", "z"],
                "For same: the part's own axis to flip. Left out: one that gives the mirror image, if any",
            )),
        ),
        ("file", optional(string("For opposite: the new file"))),
    ]);
    vec![
        ("paths", non_empty_array(string("A component's path"), "The components to mirror")),
        ("plane", optional(one_of(&["right", "front", "top"], "The assembly plane to mirror across"))),
        ("face", optional(face)),
        ("as", optional(one_of(&["same", "opposite"], "What each copy is. Left out: whichever is the mirror image"))),
        ("parts", optional(array(part, "Choices for single components or parts inside them"))),
    ]
}

pub(crate) fn pattern_params() -> Vec<(&'static str, Value)> {
    let second = object(&[
        ("direction", vector("[x, y, z]")),
        ("spacing", number("mm")),
        ("count", integer("How many along it, the first row included")),
    ]);
    let follow = object(&[
        ("path", string("The component whose part is followed")),
        ("feature", string("Its hole, pattern or sketch feature, such as Hole1")),
        ("start", optional(integer("The place the seed sits at, from 0; the nearest when left out"))),
    ]);
    vec![
        ("paths", optional(array(string("A component's path"), "The components to repeat"))),
        ("pattern_id", optional(integer("A pattern's id, to change it"))),
        ("kind", optional(one_of(&["linear", "circular", "follow"], "Needed for a new pattern"))),
        ("direction", optional(vector("Linear: [x, y, z]"))),
        ("spacing", optional(number("Linear: mm between members"))),
        ("count", optional(integer("Linear and circular: how many, the original included"))),
        ("second", optional(second)),
        ("origin", optional(vector("Circular: a point on the axis; the origin when left out"))),
        ("axis", optional(vector("Circular: the axis direction"))),
        ("angle", optional(number("Circular: degrees between members; spread over 360 when left out"))),
        ("follow", optional(follow)),
        ("skip", optional(array(integer("A member number from 1"), "Members to leave out; [] leaves none"))),
    ]
}

const ACTIONS: [&str; 13] = [
    "replace",
    "mirror",
    "pattern",
    "delete_pattern",
    "to_solid",
    "fix",
    "float",
    "suppress",
    "unsuppress",
    "component_configuration",
    "add_configuration",
    "activate_configuration",
    "export_glb",
];

/// The one tool the assistant has for these, which keeps it within the number of tools a
/// request may carry.
pub(crate) fn parts_params() -> Vec<(&'static str, Value)> {
    let mut actions = ACTIONS.to_vec();
    actions.extend(CUT_ACTIONS);
    actions.push(SCREWS_ACTION);
    actions.push(TIMELINE_ACTION);
    let mut params = vec![
        ("action", one_of(&actions, "What to do. Give only that action's fields")),
        ("paths", optional(array(string("A component's path, such as \"4\""), "The components; one for replace"))),
        ("with", optional(string("Replace: the part or assembly file that takes its place"))),
        ("path", optional(string("export_glb: the .glb file to write, for Blender, with what the timeline does"))),
        (
            "every_copy",
            optional(boolean(
                "Replace: also every other component placing the same file. to_solid: also every part of the same shape",
            )),
        ),
        (
            "within",
            optional(number(
                "to_solid: the farthest a face may lie from the mesh, mm; taken from the mesh when left out",
            )),
        ),
        (
            "configuration",
            optional(string(
                "The configuration's name. component_configuration: the part's or sub-assembly's, left out for \
                 the one its file was saved in; the others: the assembly's",
            )),
        ),
    ];
    for (name, schema) in mirror_params().into_iter().chain(pattern_params()) {
        if !params.iter().any(|(taken, _)| *taken == name) {
            params.push((name, schema));
        }
    }
    params.push(("cut", optional(crate::assembly_cuts::tools::fields())));
    params.push(("screws", optional(crate::screws::tools::fields())));
    params.push(("timeline", optional(object(&crate::mates::timeline_params()))));
    params
}

/// The single operation a call asks for: an `assembly_parts` call as the tool of its action.
pub(crate) fn unfolded(name: &str, input: &Value) -> Result<(String, Value), String> {
    if name != "assembly_parts" {
        return Ok((name.to_owned(), input.clone()));
    }
    let mut input = input.clone();
    let fields = input.as_object_mut().ok_or("bad input: not an object")?;
    let action = fields.remove("action");
    let action = action.as_ref().and_then(Value::as_str).unwrap_or_default();
    if CUT_ACTIONS.contains(&action) {
        return Ok((format!("assembly_{action}"), fields.remove("cut").unwrap_or_else(|| json!({}))));
    }
    if action == SCREWS_ACTION {
        return Ok((crate::screws::tools::NAME.into(), fields.remove("screws").unwrap_or_else(|| json!({}))));
    }
    if action == TIMELINE_ACTION {
        return Ok(("assembly_timeline".into(), fields.remove("timeline").unwrap_or_else(|| json!({}))));
    }
    if !ACTIONS.contains(&action) {
        let others = CUT_ACTIONS.join(", ");
        return Err(format!("action is one of {}, {others}, {SCREWS_ACTION} or {TIMELINE_ACTION}", ACTIONS.join(", ")));
    }
    let mut one_path = || {
        let paths = fields.remove("paths").unwrap_or_default();
        match paths.as_array().map(Vec::as_slice).unwrap_or_default() {
            [path] => Ok(path.clone()),
            _ => Err(format!("{action} takes one path in paths")),
        }
    };
    match action {
        "replace" => {
            let path = one_path()?;
            fields.insert("path".into(), path);
        }
        "component_configuration" => {
            let path = one_path()?;
            let id = path.as_str().and_then(|p| p.parse::<u32>().ok());
            let id = id.ok_or("component_configuration takes the path of one of the assembly's own components")?;
            fields.insert("component".into(), json!(id));
        }
        "add_configuration" | "activate_configuration" => {
            let name = fields.remove("configuration").ok_or("configuration names the configuration")?;
            fields.insert("name".into(), name);
        }
        _ => {}
    }
    Ok((format!("assembly_{action}"), input))
}

pub(crate) fn delete_pattern_params() -> Vec<(&'static str, Value)> {
    vec![("pattern_id", integer("The pattern's id, from model_summary"))]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplaceInput {
    path: String,
    with: PathBuf,
    #[serde(default)]
    every_copy: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SolidInput {
    paths: Vec<String>,
    #[serde(default)]
    every_copy: Option<bool>,
    #[serde(default)]
    within: Option<f64>,
}

impl SolidInput {
    fn wanted(&self) -> Result<SolidsWanted, String> {
        let chosen: Vec<OccurrencePath> = self.paths.iter().map(|p| path(p)).collect::<Result<_, _>>()?;
        if chosen.is_empty() {
            return Err("to_solid takes the meshes to convert in paths".into());
        }
        Ok(SolidsWanted { chosen, same_shape: self.every_copy.unwrap_or(false) })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FaceInput {
    path: String,
    face: String,
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum As {
    Same,
    Opposite,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PartInput {
    path: String,
    #[serde(rename = "as")]
    kind: As,
    #[serde(default)]
    flip: Option<MirrorAxis>,
    #[serde(default)]
    file: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MirrorInput {
    paths: Vec<String>,
    #[serde(default)]
    plane: Option<String>,
    #[serde(default)]
    face: Option<FaceInput>,
    #[serde(default, rename = "as")]
    kind: Option<As>,
    #[serde(default)]
    parts: Option<Vec<PartInput>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FollowInput {
    path: String,
    feature: String,
    #[serde(default)]
    start: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SecondInput {
    direction: [f64; 3],
    spacing: f64,
    count: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatternInput {
    #[serde(default)]
    paths: Option<Vec<String>>,
    #[serde(default)]
    pattern_id: Option<u32>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    direction: Option<[f64; 3]>,
    #[serde(default)]
    spacing: Option<f64>,
    #[serde(default)]
    count: Option<u32>,
    #[serde(default)]
    second: Option<SecondInput>,
    #[serde(default)]
    origin: Option<[f64; 3]>,
    #[serde(default)]
    axis: Option<[f64; 3]>,
    #[serde(default)]
    angle: Option<f64>,
    #[serde(default)]
    follow: Option<FollowInput>,
    #[serde(default)]
    skip: Option<Vec<u32>>,
}

fn read<T: serde::de::DeserializeOwned>(input: &Value) -> Result<T, String> {
    serde_json::from_value(input.clone()).map_err(|e| format!("bad input: {e}"))
}

fn path(text: &str) -> Result<OccurrencePath, String> {
    text.parse().map_err(|e| format!("{text}: {e}"))
}

fn components(paths: &[String]) -> Result<Vec<ComponentId>, String> {
    let paths = paths.iter().map(|p| path(p)).collect::<Result<Vec<_>, _>>()?;
    components_of(&paths)
}

fn choice(kind: As, flip: Option<MirrorAxis>, file: Option<PathBuf>) -> MirrorChoice {
    match kind {
        As::Same => MirrorChoice::Same { flip },
        As::Opposite => MirrorChoice::Opposite { file },
    }
}

type MirrorRequest = (MirrorPlane, Vec<(ComponentId, MirrorChoice)>, BTreeMap<OccurrencePath, MirrorChoice>);

fn mirror_request(state: &mut AppState, input: &Value) -> Result<MirrorRequest, String> {
    let input: MirrorInput = read(input)?;
    let plane = match (input.plane, input.face) {
        (Some(name), None) => MirrorPlane::datum(&name).ok_or(format!("{name} is not right, front or top"))?,
        (None, Some(face)) => super::face_plane(state, path(&face.path)?, FaceSelector::Label(face.face))?,
        _ => return Err("give plane or face, not both".into()),
    };
    let mut parts = BTreeMap::new();
    for part in input.parts.into_iter().flatten() {
        parts.insert(path(&part.path)?, choice(part.kind, part.flip, part.file));
    }
    let all = input.kind.map_or(MirrorChoice::Automatic, |kind| choice(kind, None, None));
    let items = components(&input.paths)?
        .into_iter()
        .map(|c| (c, parts.remove(&c.into()).unwrap_or_else(|| all.clone())))
        .collect();
    Ok((plane, items, parts))
}

/// A pattern as a call asks for it.
struct Asked {
    /// The pattern to change.
    id: Option<PatternId>,
    seeds: Vec<ComponentId>,
    rule: PatternRule,
    skipped: Vec<u32>,
}

/// The pattern a call asks for. What the call leaves out of a change stays as the pattern
/// has it.
fn pattern_request(state: &mut AppState, input: &Value) -> Result<Asked, String> {
    let input: PatternInput = read(input)?;
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let id = input.pattern_id.map(PatternId);
    let old = match id {
        Some(id) => Some(s.doc.assembly().pattern(id).cloned().ok_or(format!("the assembly has no pattern {id}"))?),
        None => None,
    };
    let seeds = match (&input.paths, &old) {
        (Some(paths), _) => components(paths)?,
        (None, Some(old)) => old.seeds.clone(),
        (None, None) => return Err("paths names the components to pattern".into()),
    };
    let old_rule = old.as_ref().map(|p| &p.rule);
    let kind = match (input.kind.as_deref(), old_rule) {
        (Some(kind), _) => kind.to_owned(),
        (None, Some(PatternRule::Linear { .. })) => "linear".into(),
        (None, Some(PatternRule::Circular { .. })) => "circular".into(),
        (None, Some(PatternRule::Driven { .. })) => "follow".into(),
        (None, None) => return Err("kind is linear, circular or follow".into()),
    };
    let rule = match kind.as_str() {
        "linear" => {
            let (direction, spacing, count, second) = match old_rule {
                Some(PatternRule::Linear { direction, spacing, count, second }) => {
                    (Some(*direction), Some(*spacing), Some(*count), second.clone())
                }
                _ => (None, None, None, None),
            };
            let second = input
                .second
                .map(|s| Direction { direction: s.direction, spacing: s.spacing, count: s.count })
                .or(second);
            PatternRule::Linear {
                direction: input.direction.or(direction).ok_or("a linear pattern needs a direction")?,
                spacing: input.spacing.or(spacing).ok_or("a linear pattern needs a spacing")?,
                count: input.count.or(count).ok_or("a linear pattern needs a count")?,
                second,
            }
        }
        "circular" => {
            let (origin, axis, angle, count) = match old_rule {
                Some(PatternRule::Circular { origin, axis, angle, count }) => {
                    (Some(*origin), Some(*axis), Some(*angle), Some(*count))
                }
                _ => (None, None, None, None),
            };
            let new_count = input.count;
            let count = new_count.or(count).ok_or("a circular pattern needs a count")?;
            // Members spread round the whole circle stay spread when their count changes.
            let spread = angle.is_none_or(|a| old_rule.is_some_and(|r| (a * f64::from(r.len()) - 360.0).abs() < 1e-9));
            let angle = match input.angle {
                Some(angle) => angle,
                None if spread => 360.0 / f64::from(count.max(1)),
                None => angle.unwrap_or_default(),
            };
            PatternRule::Circular {
                origin: input.origin.or(origin).unwrap_or_default(),
                axis: input.axis.or(axis).ok_or("a circular pattern needs an axis")?,
                angle,
                count,
            }
        }
        "follow" => match (input.follow, old_rule) {
            (Some(follow), _) => {
                let [component] = components(&[follow.path])?[..] else {
                    return Err("follow one component".into());
                };
                s.doc.follow_rule(component, &follow.feature, &seeds, follow.start).map_err(refusal_words)?
            }
            (None, Some(rule @ PatternRule::Driven { .. })) => rule.clone(),
            _ => return Err("follow names the component and feature to follow".into()),
        },
        other => return Err(format!("{other} is not linear, circular or follow")),
    };
    let skipped = match (input.skip, &old) {
        (Some(skip), _) => skip,
        (None, Some(old)) => old.left_out_under(&rule),
        (None, None) => Vec::new(),
    };
    Ok(Asked { id, seeds, rule, skipped })
}

fn execute(state: &mut AppState, name: &str, input: &Value) -> Result<Value, String> {
    if state.assembly.session.is_none() {
        return Err("no assembly is open".into());
    }
    let (name, input) = unfolded(name, input)?;
    if crate::assembly_cuts::tools::NAMES.contains(&name.as_str()) {
        return crate::assembly_cuts::tools::execute(state, &name, &input);
    }
    if name == crate::screws::tools::NAME {
        return crate::screws::tools::execute(state, &input);
    }
    let done = crate::mates::tools::run(state, &name, &input);
    if let Some(done) = done.or_else(|| crate::interference::tools::run(state, &name, &input)) {
        return done;
    }
    let input = &input;
    if name == "assembly_export_glb"
        && let Some(done) = crate::assembly_files::tools::run(state, &name, input)
    {
        return done;
    }
    if let Some(done) = crate::configurations::tools::run(state, &name, input) {
        return done;
    }
    let mut answer = match name.as_str() {
        "assembly_fix" | "assembly_float" => {
            let fixed = name == "assembly_fix";
            crate::assembly::set_fixed(state, &fixed_paths(input)?, fixed)?;
            json!({ "fixed": fixed })
        }
        "assembly_suppress" | "assembly_unsuppress" => {
            let said = crate::assembly::set_suppressed(state, &fixed_paths(input)?, name == "assembly_suppress")?;
            json!({ "said": said })
        }
        "assembly_delete_pattern" => {
            let id = input["pattern_id"].as_u64().and_then(|n| u32::try_from(n).ok());
            let id = id.ok_or("pattern_id names the pattern")?;
            super::delete_pattern(state, PatternId(id))?;
            json!({ "deleted": id })
        }
        "assembly_replace" => {
            let input: ReplaceInput = read(input)?;
            let [component] = components(&[input.path])?[..] else { return Err("replace one component".into()) };
            let done = super::replace(state, component, With::File(input.with), input.every_copy)?;
            json!({ "replaced": done.components, "unresolved_mates": done.unresolved, "notes": done.notes })
        }
        "assembly_to_solid" => {
            let input: SolidInput = read(input)?;
            crate::to_solid::run(state, &input.wanted()?, input.within)?.answer()
        }
        "assembly_mirror" => {
            let (plane, items, inner) = mirror_request(state, input)?;
            let done = super::mirror(state, &plane, &items, &inner)?;
            json!({ "added": done.components, "files": done.files, "mirror_image": done.exact, "notes": done.notes })
        }
        _ => {
            let Asked { id, seeds, rule, skipped } = pattern_request(state, input)?;
            json!({ "pattern": super::put_pattern(state, id, seeds, rule, skipped)? })
        }
    };
    answer["assembly"] = crate::assembly::tools::summary(state).unwrap_or_default();
    Ok(answer)
}

pub(crate) fn run(state: &mut AppState, name: &str, input: &Value) -> Option<Result<Value, String>> {
    NAMES.contains(&name).then(|| execute(state, name, input))
}

/// The components a fix, float, suppress or unsuppress names.
fn fixed_paths(input: &Value) -> Result<Vec<OccurrencePath>, String> {
    let paths = input["paths"].as_array().filter(|paths| !paths.is_empty());
    let paths = paths.ok_or("fix, float, suppress and unsuppress take the components in paths")?;
    paths.iter().map(|p| path(p.as_str().unwrap_or_default())).collect()
}

/// What a card lists: each thing the call sets, and what it will be.
pub(crate) type CardRows = Vec<(String, String)>;
/// A card: what the call does, in one line, and its rows.
pub(crate) type Card = (String, CardRows);

/// The rows of a card for a change, from what the change sets as it was and as it will be, each
/// under the same name in both: what it becomes, and what it was when that differs. What only
/// `was` has goes. A user agrees to what the card shows, so whoever lists the two takes the
/// request apart field by field and leaves none out.
pub(crate) fn compared(was: CardRows, now: CardRows) -> CardRows {
    let gone = was.iter().filter(|(what, _)| !now.iter().any(|(named, _)| named == what));
    let gone: CardRows = gone.map(|(what, was)| (what.clone(), format!("none; was {was}"))).collect();
    let row = |(what, now): (String, String)| match was.iter().find(|(named, _)| *named == what) {
        Some((_, was)) if *was != now => (what, format!("{now}; was {was}")),
        _ => (what, now),
    };
    now.into_iter().map(row).chain(gone).collect()
}

pub(crate) fn labels_of(state: &AppState, paths: &[OccurrencePath]) -> String {
    paths.iter().map(|p| label_of(state, p)).collect::<Vec<_>>().join(", ")
}

fn labels(state: &AppState, components: &[ComponentId]) -> String {
    let paths: Vec<OccurrencePath> = components.iter().map(|c| (*c).into()).collect();
    labels_of(state, &paths)
}

/// Everything a pattern is made of.
fn pattern_rows(state: &AppState, seeds: &[ComponentId], rule: &PatternRule, skipped: &[u32]) -> CardRows {
    let point = |[x, y, z]: &[f64; 3]| format!("({x}, {y}, {z})");
    let mut rows = vec![("Components", labels(state, seeds))];
    match rule {
        PatternRule::Linear { direction, spacing, count, second } => {
            rows.push(("Pattern", format!("{count} in a line, {spacing} mm apart")));
            rows.push(("Along", point(direction)));
            if let Some(Direction { direction, spacing, count }) = second {
                let along = point(direction);
                rows.push(("Second direction", format!("{count} rows, {spacing} mm apart, along {along}")));
            }
        }
        PatternRule::Circular { origin, axis, angle, count } => {
            rows.push(("Pattern", format!("{count} round an axis, {angle}° apart")));
            rows.push(("Axis", format!("{} through {}", point(axis), point(origin))));
        }
        // The document and the feature's number say again which component and feature it is.
        PatternRule::Driven { component, document: _, feature: _, name, places } => {
            let count = places.iter().filter(|p| !p.gone).count();
            rows.push(("Pattern", format!("{count} places of {name} in {}", labels(state, &[*component]))));
        }
    }
    if !skipped.is_empty() {
        let numbers: Vec<String> = skipped.iter().map(ToString::to_string).collect();
        rows.push(("Left out", format!("members {}", numbers.join(", "))));
    }
    rows.into_iter().map(|(what, said)| (what.to_owned(), said)).collect()
}

/// What a mirrored copy is, in words.
fn mirrored_as(choice: &MirrorChoice) -> String {
    match choice {
        MirrorChoice::Automatic => "whichever is the mirror image".into(),
        MirrorChoice::Same { flip: None } => "the same file, turned".into(),
        MirrorChoice::Same { flip: Some(axis) } => format!("the same file, turned, its {axis:?} axis flipped"),
        MirrorChoice::Opposite { file: None } => "opposite hand".into(),
        MirrorChoice::Opposite { file: Some(file) } => format!("opposite hand: {}", file.display()),
    }
}

pub(crate) fn label_of(state: &AppState, path: &OccurrencePath) -> String {
    let s = state.assembly.session.as_ref();
    s.and_then(|s| s.doc.table().find(path).map(|row| s.doc.listed_label(row))).unwrap_or_else(|| path.to_string())
}

/// What the card says an assistant's call will do, after checking that it can.
fn card(state: &mut AppState, name: &str, input: &Value) -> Result<Card, String> {
    let s = state.assembly.session.as_ref().ok_or("no assembly is open")?;
    let (name, input) = unfolded(name, input)?;
    if name == "assembly_timeline" {
        return crate::mates::tools::timeline_card(&s.doc, &input);
    }
    if crate::assembly_cuts::tools::NAMES.contains(&name.as_str()) {
        return crate::assembly_cuts::tools::card(state, &name, &input);
    }
    if name == crate::screws::tools::NAME {
        return crate::screws::tools::card(state, &input);
    }
    let input = &input;
    match name.as_str() {
        "assembly_fix" | "assembly_float" => {
            let ids = fixed_paths(input)?.iter().map(|p| label_of(state, p)).collect::<Vec<_>>().join(", ");
            let verb = if name == "assembly_fix" { "Fix" } else { "Float" };
            Ok((format!("{verb} {ids}"), Vec::new()))
        }
        "assembly_suppress" | "assembly_unsuppress" => {
            let verb = if name == "assembly_suppress" { "Suppress" } else { "Unsuppress" };
            let truth = s.doc.assembly();
            let here = truth.configurations.iter().find(|c| c.is_active()).map(|c| format!(" in {}", c.name));
            Ok((format!("{verb} {}{}", labels_of(state, &fixed_paths(input)?), here.unwrap_or_default()), Vec::new()))
        }
        "assembly_add_configuration" | "assembly_activate_configuration" => {
            let what = if name == "assembly_add_configuration" { "Add" } else { "Activate" };
            let named = input["name"].as_str().unwrap_or_default();
            Ok((format!("{what} configuration {named}"), Vec::new()))
        }
        "assembly_component_configuration" => {
            let id = input["component"].as_u64().and_then(|n| u32::try_from(n).ok());
            let id = ComponentId(id.ok_or("component is the component's id")?);
            let shown = input["configuration"].as_str().unwrap_or("the configuration its file was saved in");
            Ok((format!("Show {} in {shown}", labels(state, &[id])), Vec::new()))
        }
        "assembly_delete_pattern" => {
            let id = input["pattern_id"].as_u64().and_then(|n| u32::try_from(n).ok());
            let id = PatternId(id.ok_or("pattern_id names the pattern")?);
            let pattern = s.doc.assembly().pattern(id).ok_or(format!("the assembly has no pattern {id}"))?;
            let rows = pattern_rows(state, &pattern.seeds, &pattern.rule, &pattern.skipped);
            Ok((format!("Delete pattern {id} and its copies"), rows))
        }
        "assembly_export_glb" => {
            let file = input["path"].as_str().ok_or("export_glb names the file in path")?;
            Ok((format!("Export {file} for Blender"), Vec::new()))
        }
        "assembly_replace" => {
            let input: ReplaceInput = read(input)?;
            let cs = components(&[input.path])?;
            let which = if input.every_copy { " and every copy of it" } else { "" };
            let summary = format!("Replace {}{which}", labels(state, &cs));
            Ok((summary, vec![("With".into(), input.with.display().to_string())]))
        }
        "assembly_to_solid" => {
            let input: SolidInput = read(input)?;
            let wanted = input.wanted()?;
            let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
            let plan = s.doc.plan_solids(&wanted).map_err(refusal_words)?;
            let rows = plan.shapes.iter().flat_map(|shape| {
                let places = format!("{} triangles", shape.mesh.triangle_count());
                shape.looks.iter().map(move |look| (look.name.clone(), places.clone()))
            });
            let mut rows: Vec<(String, String)> = rows.collect();
            if let Some(mm) = input.within {
                rows.push(("Fitted within".into(), soliddraft_assembly::millimetres(mm)));
            }
            let named = wanted.chosen.iter().map(|p| label_of(state, p)).collect::<Vec<_>>().join(", ");
            let more = if wanted.same_shape { " and every part of the same shape" } else { "" };
            Ok((format!("Convert {named}{more} to solid"), rows))
        }
        "assembly_mirror" => {
            let (plane, items, inner) = mirror_request(state, input)?;
            let across = match (&input["plane"], &input["face"]) {
                (Value::String(plane), _) => format!("The {plane} plane"),
                (_, face) => {
                    let part = path(face["path"].as_str().unwrap_or_default())?;
                    format!("{} of {}", face["face"].as_str().unwrap_or_default(), label_of(state, &part))
                }
            };
            let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
            let planned = s.doc.mirror_plan(&plane, &items, &inner).map_err(refusal_words)?;
            let mut rows = vec![("Across".to_owned(), across)];
            rows.extend(planned.iter().map(|copy| {
                let what = crate::assembly::with_notes(mirrored_as(&copy.choice), &copy.notes);
                (labels(state, &[copy.source]), what)
            }));
            rows.extend(inner.iter().map(|(part, choice)| (label_of(state, part), mirrored_as(choice))));
            Ok((format!("Mirror {} component(s)", planned.len()), rows))
        }
        _ => {
            let Asked { id, seeds, rule, skipped } = pattern_request(state, input)?;
            let s = state.assembly.session.as_ref().ok_or("no assembly is open")?;
            let old = id.and_then(|id| s.doc.assembly().pattern(id));
            let was = old.map_or_else(Vec::new, |p| pattern_rows(state, &p.seeds, &p.rule, &p.skipped));
            let summary = match id {
                Some(id) => format!("Change pattern {id}"),
                None => format!("Pattern {}", labels(state, &seeds)),
            };
            Ok((summary, compared(was, pattern_rows(state, &seeds, &rule, &skipped))))
        }
    }
}

/// The assistant's way in: a card the user applies, or the change itself with auto-apply
/// on. `None` for another tool, or a caller that runs at once.
pub(crate) fn propose(
    state: &mut AppState,
    name: &str,
    input: &Value,
    caller: &Caller,
) -> Option<Result<Value, String>> {
    if !NAMES.contains(&name) || !matches!(caller, Caller::Assistant { .. }) {
        return None;
    }
    // Asking where the parts are at a time changes nothing.
    if input["action"] == TIMELINE_ACTION && !crate::mates::tools::timeline_changes(&input["timeline"]) {
        return None;
    }
    if state.chat.book.auto_apply {
        return None;
    }
    Some(card(state, name, input).map(|(summary, rows)| {
        let call = ProposedCall { tool: name.to_owned(), input: input.clone() };
        let id = state.chat.book.propose_app(&state.doc, call, summary, rows, caller.clone());
        json!({
            "proposal_id": id, "status": "pending",
            "note": "The user now sees a card with Apply and Discard. Nothing changes until they apply it; tell \
                     them what it does.",
        })
    }))
}

/// Starts a change that can take minutes behind the window's own progress and Cancel, for a user
/// who is there to see it. `None` for the others.
fn in_window(state: &mut AppState, call: &ProposedCall, asked: AskedBy) -> Option<Result<(), String>> {
    let (one, input) = unfolded(&call.tool, &call.input).ok()?;
    if one == "assembly_export_glb" {
        let path = input["path"].as_str().ok_or_else(|| "export_glb names the file in path".to_owned());
        return Some(path.and_then(|path| {
            crate::assembly_files::blender::begin(state, path.into(), asked, crate::behind::Over::named())
        }));
    }
    if one != "assembly_to_solid" {
        return None;
    }
    let input = read(&input).and_then(|input: SolidInput| Ok((input.wanted()?, input.within)));
    Some(input.and_then(|(wanted, within)| crate::to_solid::begin(state, &wanted, within, asked)))
}

/// Starts such a change for a call of the assistant that needs no click. Its answer comes once
/// the work has ended ([`crate::to_solid::ToSolid::answer`]). `None` when the call runs at once.
pub(crate) fn start_for_assistant(
    state: &mut AppState,
    name: &str,
    input: &Value,
    caller: &Caller,
) -> Option<Result<(), String>> {
    if !matches!(caller, Caller::Assistant { .. }) || !state.chat.book.auto_apply {
        return None;
    }
    let card = input["proposal_id"].as_str().filter(|id| name == "apply" && is_proposal(state, id));
    let call = match card {
        Some(id) => match agreed(state, id) {
            Ok(call) => call,
            Err(why) => return Some(Err(why)),
        },
        None if NAMES.contains(&name) => ProposedCall { tool: name.to_owned(), input: input.clone() },
        None => return None,
    };
    in_window(state, &call, AskedBy { card: card.map(str::to_owned), waits: true })
}

/// Whether proposal `id` is one of these changes.
pub(crate) fn is_proposal(state: &AppState, id: &str) -> bool {
    state.chat.book.get(id).and_then(|p| p.call.as_ref()).is_some_and(|call| NAMES.contains(&call.tool.as_str()))
}

/// The call of a pending proposal. It runs on the assembly as it is now, so one that would no
/// longer do what its card shows is refused, as a part's is.
fn agreed(state: &mut AppState, id: &str) -> Result<ProposedCall, String> {
    let call = state.chat.book.pending_call(&state.doc, id)?;
    let (summary, rows) = card(state, &call.tool, &call.input)?;
    if state.chat.book.get(id).is_some_and(|p| p.summary == summary && p.rows == rows) {
        return Ok(call);
    }
    Err(format!(
        "{id} is out of date: the assembly changed since its card was made, and it would no longer do what the card \
         shows. Discard it and ask again."
    ))
}

/// Runs a pending proposal for the user. `None` when it only started: the card then stays as it
/// is until the work has ended.
pub(crate) fn apply_proposal(state: &mut AppState, id: &str) -> Result<Option<Value>, String> {
    let call = agreed(state, id)?;
    if let Some(started) = in_window(state, &call, AskedBy { card: Some(id.to_owned()), waits: false }) {
        return started.map(|()| None);
    }
    let answer = execute(state, &call.tool, &call.input)?;
    state.chat.book.applied_by_app(&mut state.doc, id)?;
    Ok(Some(answer))
}
