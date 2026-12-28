//! What a script can call: the declarations come from the command registry.
//!
//! Every recipe verb is a function by its registry id, with the registry's description and
//! argument schema, so a new verb is in scripts as soon as it is in the registry. The other
//! part commands that make sense in a script are listed here, and so are the few functions
//! only a script has. File, window, drawing and assembly commands are left out: a script
//! edits one part and reaches no file.

use std::sync::LazyLock;

use serde_json::{Value, json};
use soliddraft_assistant::tools::schema::{array, boolean, integer, number, object, one_of, optional, string};
use soliddraft_script::Function;
use soliddraft_script::declarations::GLOBALS;

use crate::commands::{self, CommandSpec};
use crate::generators::{self, GENERATORS, STANDARD_PART};

/// How a function runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A command that changes the part.
    Command,
    /// A registry command that reads the part.
    Read,
    /// A function only scripts have.
    Script,
}

/// One function of `part`.
#[derive(Clone, Debug)]
pub struct PartFunction {
    pub name: String,
    pub doc: String,
    pub input: Value,
    pub result: Value,
    pub kind: Kind,
}

/// The commands that change the part as a verb does, and are none or not all of them ones.
const COMMANDS: [&str; 5] = ["rename", "edit_dimension", "delete_feature", "suppress", "grade_field"];

/// Named alone in `functions`, it asks for the script the part keeps.
pub(super) const OWN: &str = "script";

/// The function behind `size`, which a script calls without `part`.
pub(super) const SIZE: &str = "size";

const SIDES: [&str; 6] = ["top", "bottom", "front", "back", "left", "right"];

/// The functions that find faces and edges by what they are.
const FINDS: [&str; 4] = ["face", "faces", "edge", "edges"];

/// Whether a function only finds faces or edges.
pub(super) fn finds(name: &str) -> bool {
    FINDS.contains(&name)
}

/// Every function, in the order the declarations list them.
pub fn all() -> &'static [PartFunction] {
    static ALL: LazyLock<Vec<PartFunction>> = LazyLock::new(|| {
        let mut all = script_functions();
        for command in commands::verbs().chain(COMMANDS.iter().filter_map(|id| commands::get(id))) {
            if all.iter().all(|f| f.name != command.id) {
                all.push(of_command(command, Kind::Command, made()));
            }
        }
        for (id, result) in reads() {
            all.extend(commands::get(id).map(|command| of_command(command, Kind::Read, result)));
        }
        all
    });
    &ALL
}

/// A command's text for the people who write scripts: it names this script where the
/// registry names a proposal, and leaves out what is said about how shapes are computed.
fn for_scripts(text: &str) -> String {
    // A "proven midpoint" is a midpoint to a script.
    const PROVEN: &str = "proven ";
    const INSIDE: [&str; 7] = ["catallax", "kernel", "certif", "proof", "prove", "proposal", "undo step"];
    let text = text.replace("line of this proposal", "command of this script").replace(PROVEN, "");
    let (mut kept, mut sentence) = (String::new(), String::new());
    for piece in text.split_inclusive(". ") {
        sentence.push_str(piece);
        let lower = sentence.to_lowercase();
        if !INSIDE.iter().any(|word| lower.contains(word)) {
            kept.push_str(&sentence);
        }
        sentence.clear();
    }
    kept.trim_end().to_owned()
}

/// A schema with every description in script words.
fn described(mut schema: Value) -> Value {
    match &mut schema {
        Value::Object(fields) => {
            for (key, value) in fields.iter_mut() {
                *value = match value.take() {
                    Value::String(text) if key == "description" => Value::String(for_scripts(&text)),
                    other => described(other),
                };
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| *item = described(item.take())),
        _ => {}
    }
    schema
}

fn of_command(command: &CommandSpec, kind: Kind, result: Value) -> PartFunction {
    PartFunction {
        name: command.id.into(),
        doc: for_scripts(&command.description()),
        input: described(object(&(command.params)())),
        result,
        kind,
    }
}

/// The TypeScript declarations of everything a script can use, as `soliddraft script types`
/// writes them.
pub fn declarations() -> String {
    soliddraft_script::declarations(
        "What a SolidDraft script can use. Written by `soliddraft script types` from the command list; do not edit it.\n\nA script is one TypeScript program. It runs on a copy of the part, and the part changes, as one undo step, only when the script ends without an error. Lengths are millimetres, angles are degrees and Z is up. A command returns the names of what it made; pass those names to later commands, and find faces and edges with part.face, part.faces, part.edge and part.edges.",
        &all().iter().filter(|f| f.name != SIZE).map(declared).collect::<Vec<_>>(),
    )
}

/// The declarations of the functions named, or every function's name with its first
/// sentence when none are. The standard parts are asked for the same way: they are listed
/// with their sizes, and one that is named answers its script.
pub fn describe(names: &[&str]) -> Result<String, String> {
    let functions = || all().iter().filter(|f| f.name != SIZE);
    if names.is_empty() {
        let first = |doc: &str| doc.split_once(". ").map_or(doc, |(first, _)| first).trim_end_matches('.').to_owned();
        let globals = GLOBALS.iter().filter(|(name, ..)| *name != "part" && *name != "console");
        let globals = globals.map(|(name, doc, _)| format!("{name}: {}\n", first(doc)));
        let functions = functions().map(|f| format!("part.{}: {}\n", f.name, first(&f.doc)));
        let parts = GENERATORS.iter().map(|generator| generator.line() + "\n");
        return Ok(globals.chain(functions).chain(parts).collect());
    }
    names
        .iter()
        .map(|name| {
            if let Some(id) = name.trim().strip_prefix(STANDARD_PART) {
                let known = || GENERATORS.map(|generator| generator.id).join(", ");
                let generator = generators::get(id);
                let generator =
                    generator.ok_or_else(|| format!("there is no standard part {id}; there are {}", known()))?;
                return Ok(generator.source.to_owned());
            }
            let name = name.trim().trim_start_matches("part.");
            if let Some((_, doc, declaration)) = GLOBALS.iter().find(|(global, ..)| *global == name) {
                return Ok(format!("// {doc}\n{declaration}\n"));
            }
            let function = functions().find(|f| f.name == name).ok_or_else(|| format!("there is no part.{name}"))?;
            Ok(soliddraft_script::declarations::declaration(&declared(function)))
        })
        .collect()
}

fn declared(f: &PartFunction) -> Function {
    Function { name: f.name.clone(), doc: f.doc.clone(), input: f.input.clone(), result: f.result.clone() }
}

/// What a command that changes the part returns.
fn made() -> Value {
    object(&[
        (
            "feature",
            json!({"type": ["string", "null"], "description": "The feature it made or changed; null when it was neither"}),
        ),
        ("made", array(string("A feature's name"), "Every feature it made")),
    ])
}

/// An object whose listed fields are always there, among others.
fn open_object(fields: &[(&str, Value)]) -> Value {
    let mut schema = object(fields);
    schema["additionalProperties"] = json!(true);
    schema
}

fn point(what: &str) -> Value {
    array(number("mm"), what)
}

/// The registry commands a script reads the part with, and what each returns.
fn reads() -> Vec<(&'static str, Value)> {
    // A lattice or gyroid shows one region in place of faces, and nothing of it is measured.
    let or_none = |mut schema: Value| {
        schema["type"] = json!([schema["type"], "null"]);
        schema
    };
    let kinds = ["plane", "cylinder", "cone", "sphere", "torus", "spline", "other", "field display region"];
    let face = open_object(&[
        ("name", string("Its name, for a command that takes a face")),
        ("surface", one_of(&kinds, "Its type")),
        ("area_mm2", or_none(number("Its area; null for a lattice or gyroid"))),
        ("centroid", or_none(point("Its centre [x, y, z]; null for a lattice or gyroid"))),
    ]);
    let edge = open_object(&[
        ("name", string("Its name, for a command that takes an edge")),
        ("length_mm", number("Its length")),
        ("midpoint", point("Its middle [x, y, z]")),
        ("faces", array(string("A face's name"), "The faces it joins")),
    ]);
    let feature = |more: &[(&str, Value)]| {
        let mut fields = vec![
            ("name", string("Its name in the tree")),
            ("type", optional(string("What it is, such as extrude"))),
            ("status", string("ok, or what stops it")),
        ];
        fields.extend(more.iter().cloned());
        open_object(&fields)
    };
    vec![
        (
            "model_summary",
            open_object(&[
                ("part", string("The part's name")),
                ("features", array(feature(&[]), "Every feature in tree order")),
            ]),
        ),
        (
            "feature",
            feature(&[("faces", array(face, "The faces it made")), ("edges", array(edge, "The edges it made"))]),
        ),
        ("flat_pattern", flat_pattern()),
        ("draft_check", draft_check()),
        ("measure_entity", open_object(&[])),
        ("measure", open_object(&[])),
    ]
}

/// What `part.draft_check` returns.
fn draft_check() -> Value {
    let face = object(&[
        ("face", string("Its name")),
        ("angle", number("The least it leans from the pull anywhere, degrees")),
        ("why", string("Why it is listed")),
        ("estimated", boolean("The angle is read from the display")),
    ]);
    object(&[
        ("angle", number("The least draft accepted, degrees")),
        ("pull", array(number("mm"), "The way the mould opens, [x, y, z]")),
        ("summary", string("The result in a line")),
        ("sloped_faces", number("How many faces need draft: all but those square to the pull")),
        ("passed", number("How many of them have it")),
        ("listed", array(face, "The faces without enough, and the catches of snap hooks")),
    ])
}

/// What `part.flat_pattern` returns.
fn flat_pattern() -> Value {
    let at = |what: &str| array(number("mm"), what);
    let curve = || open_object(&[("type", one_of(&["line", "arc", "circle", "spline"], "Which curve it is"))]);
    let bend = object(&[
        ("feature", json!({"type": ["string", "null"], "description": "The flange that made it"})),
        ("from", at("Where its line starts, [x, y]")),
        ("to", at("Where its line ends, [x, y]")),
        ("direction", one_of(&["up", "down"], "Which way it folds")),
        ("angle", number("degrees")),
        ("radius", number("The inside radius, mm")),
        ("allowance", number("The flat length the bend takes, mm")),
    ]);
    object(&[
        ("thickness", number("mm")),
        ("size", at("Its size across and up")),
        ("outline", array(curve(), "The outline, one closed chain")),
        ("holes", array(array(curve(), "One closed chain"), "Every hole")),
        ("bends", array(bend, "Every bend line")),
    ])
}

/// What `part.measure_part` returns, and what a run reports.
fn measurements() -> Value {
    let maybe = |what: &str| json!({"type": ["number", "null"], "description": what});
    let estimate =
        || ("estimate", optional(string("Set when the volume and mass are estimates of an approximate shape")));
    object(&[
        estimate(),
        ("volume_mm3", maybe("The volume of every body together; null when one can't be measured")),
        ("mass_g", maybe("The mass of every body together; null until each has a material with a density")),
        (
            "bodies",
            array(
                object(&[
                    ("name", string("The body's name")),
                    ("volume_mm3", maybe("Its volume")),
                    ("mass_g", maybe("Its mass")),
                    ("material", json!({"type": ["string", "null"], "description": "Its material"})),
                    estimate(),
                ]),
                "Each separate body",
            ),
        ),
        (
            "clashes",
            array(
                object(&[
                    ("bodies", array(string("A body's name"), "The two bodies")),
                    ("volume_mm3", number("How much space they share")),
                    estimate(),
                ]),
                "Bodies that share space",
            ),
        ),
        (
            "not_compared",
            array(array(string("A body's name"), "Two bodies"), "Pairs whose shared space can't be worked out"),
        ),
    ])
}

fn script_functions() -> Vec<PartFunction> {
    let script = |name: &str, doc: &str, fields: &[(&str, Value)], result: Value| PartFunction {
        name: name.into(),
        doc: doc.into(),
        input: object(fields),
        result,
        kind: Kind::Script,
    };
    let feature = || ("feature", optional(string("Only what this feature made, by its name in the tree")));
    let side = |what: &str| ("side", optional(one_of(&SIDES, what)));
    let face = [
        feature(),
        side("Only flat faces that face this way, and of those the outermost"),
        (
            "surface",
            optional(one_of(&["plane", "cylinder", "cone", "sphere", "torus", "spline"], "Only faces of this type")),
        ),
    ];
    let edge = [
        feature(),
        ("face", optional(string("Only edges around this face, by its name"))),
        (
            "between",
            optional(array(
                string("A face's name"),
                "Only the edge where these two faces meet. It stays that edge when others come or go",
            )),
        ),
        ("ends_at", optional(array(string("A face's name"), "Only edges with an end on each of these faces"))),
        side("Only edges that lie flat on the outermost level this way"),
        ("curve", optional(one_of(&["line", "circle", "ellipse", "spline"], "Only edges of this type"))),
        ("along", optional(one_of(&["x", "y", "z"], "Only straight edges along this axis"))),
    ];
    let same = "The same question finds the same ones after an earlier size changes.";
    vec![
        PartFunction {
            kind: Kind::Command,
            ..script(
                "start_over",
                "Removes every feature, so the script builds the part from nothing. Put it before the first command of a script that describes the whole part. It takes the part's materials, named values and configurations away too. The part keeps a script that starts over, and the two stay in step. It can name the part: part.start_over({ name: \"Plain washer\", size: `M${diameter}` }).",
                &[
                    (
                        "name",
                        optional(string(
                            "What the part is called. Its file gets this name; one the user calls otherwise keeps the user's",
                        )),
                    ),
                    (
                        "size",
                        optional(string(
                            "Which size it is. The part, parts lists and drawings show it after the name, and it follows the sizes",
                        )),
                    ),
                ],
                made(),
            )
        },
        PartFunction {
            kind: Kind::Command,
            ..script(
                "draw",
                "Adds a sketch from all of its geometry, relations and dimensions, in the plane's own coordinates. Save as script writes a sketch drawn by hand this way. part.sketch is shorter for circles, rectangles and slots.",
                &[
                    ("plane", string("top, front, right, a reference plane or a flat face, by name")),
                    ("offset", optional(number("Distance from it, mm"))),
                    (
                        "entities",
                        array(
                            open_object(&[("id", number("Its number, from 1"))]),
                            "Lines, arcs, circles and other curves",
                        ),
                    ),
                    (
                        "constraints",
                        optional(array(
                            open_object(&[("id", number("Its number, from 1"))]),
                            "Relations and dimensions between the entities. Change a dimension's value to change the sketch",
                        )),
                    ),
                    ("patterns", optional(array(open_object(&[]), "Linked patterns"))),
                    ("polygons", optional(array(open_object(&[]), "Linked polygons"))),
                    ("links", optional(array(open_object(&[]), "Curves that follow the part"))),
                ],
                made(),
            )
        },
        PartFunction {
            kind: Kind::Command,
            ..script(
                "add",
                "Adds a feature from its whole definition. Save as script writes a feature this way when no other command says all of it. Use the other commands in a script of your own.",
                &[
                    ("definition", open_object(&[("type", string("What the feature is, such as extrude"))])),
                    ("body", optional(integer("The body it goes in, from 1"))),
                ],
                made(),
            )
        },
        script(
            SIZE,
            "",
            &[
                ("name", string("")),
                ("value", number("")),
                ("min", optional(number(""))),
                ("max", optional(number(""))),
                ("choices", optional(array(number(""), ""))),
                ("label", optional(string(""))),
            ],
            number(""),
        ),
        script(
            "face",
            &format!(
                "The one face that matches, such as the top of a feature: part.face({{ feature: \"Base\", side: \"top\" }}). It is an error when none or several match. {same}"
            ),
            &face,
            string("The face's name"),
        ),
        script("faces", &format!("Every face that matches. {same}"), &face, array(string("A face's name"), "")),
        script(
            "edge",
            &format!("The one edge that matches. It is an error when none or several match. {same}"),
            &edge,
            string("The edge's name"),
        ),
        script(
            "edges",
            &format!(
                "Every edge that matches, such as every edge of a hole: part.edges({{ feature: \"Bore\" }}). {same}"
            ),
            &edge,
            array(string("An edge's name"), ""),
        ),
        script(
            "measure_part",
            "The part's volume, its mass and any bodies that share space, as the part is now. A run reports the same at its end.",
            &[],
            measurements(),
        ),
    ]
}

/// The `run_script` tool's parameters.
pub fn run_params() -> Vec<(&'static str, Value)> {
    vec![
        ("script", optional(string("The TypeScript program. It calls the functions of `part`"))),
        ("summary", optional(string("One line on what it does, for the undo step and the card's title"))),
        (
            "functions",
            optional(array(
                string("A function's name, such as extrude"),
                "In place of a script: answers the TypeScript declarations of these functions, and runs nothing. An empty list names every function and every standard part with one line each. A standard part's name, such as \"standard_part.bolt\", answers its script: run it with other numbers in its size lines. [\"script\"] answers the script the part keeps: change that one and run all of it to edit a part made by a script",
            )),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_verb_is_a_typed_function_in_plain_words() {
        let text = declarations();
        for verb in commands::verbs() {
            assert!(text.contains(&format!("\n  {}(", verb.id)), "{} has no declaration", verb.id);
        }
        for id in COMMANDS.iter().chain(reads().iter().map(|(id, _)| id)) {
            assert!(commands::get(id).is_some_and(|c| c.agents.has_tool()), "{id} is no command");
        }
        for word in ["catallax", "kernel", "proposal", "unproved", "certif", "proof"] {
            let line = text.lines().find(|line| line.to_lowercase().contains(word));
            assert_eq!(line, None, "`{word}` is in the declarations");
        }
        for f in all() {
            assert_eq!(text.matches(&format!("\n  {}(", f.name)).count(), usize::from(f.name != SIZE), "{}", f.name);
        }
        for expected in ["\"plane\" | \"cylinder\"", "area_mm2: number | null;", "centroid: number[] | null;"] {
            assert!(text.contains(expected), "{expected}");
        }
        assert!(describe(&["part.hole", "edges"]).unwrap().contains("hole(input: {"));
        assert!(describe(&["weld"]).is_err());
        assert!(describe(&["size"]).unwrap().contains("declare function size("));
        // Every function, with version and print; `size` is one of both. Then the standard parts.
        assert_eq!(describe(&[]).unwrap().lines().count(), all().len() + 2 + GENERATORS.len());
        assert!(
            describe(&[])
                .unwrap()
                .contains("\nstandard_part.bolt: Hexagon head screw, ISO 4017. Sizes: diameter 8, length 30\n")
        );
        assert_eq!(describe(&["standard_part.bolt"]).unwrap(), generators::get("bolt").unwrap().source);
        assert!(describe(&["standard_part.cog"]).unwrap_err().contains("bolt, cap_screw, nut, washer"));
    }
}
