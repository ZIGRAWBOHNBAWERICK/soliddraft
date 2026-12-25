//! Writes TypeScript declarations from JSON schemas.

use std::fmt::Write;

use serde_json::Value;

/// One function of `part`.
#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    /// Its name.
    pub name: String,
    /// What it does, for its comment.
    pub doc: String,
    /// The JSON schema of its one argument, an object.
    pub input: Value,
    /// The JSON schema of what it returns.
    pub result: Value,
}

/// The `.d.ts` text of `part`, after `heading` as a comment.
pub fn declarations(heading: &str, functions: &[Function]) -> String {
    let mut out = String::new();
    comment(&mut out, heading, "");
    for (_, doc, declaration) in GLOBALS {
        out.push('\n');
        comment(&mut out, doc, "");
        out.push_str(declaration);
        out.push('\n');
    }
    out.push_str("\ninterface Part {\n");
    for (i, function) in functions.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&declaration(function));
    }
    out.push_str("}\n");
    out
}

/// What a program reaches besides the functions of `part`: each name, what it is, and its
/// declaration.
pub const GLOBALS: [(&str, &str, &str); 5] = [
    (
        "version",
        "The version of these declarations a script is written for. It goes on the script's first line, by itself: version(1). A script without it runs as version 1.",
        "declare function version(number: 1): void;",
    ),
    (
        "size",
        "Declares a size of the part and returns its number: const width = size(\"width\", 40, { min: 10, max: 100, label: \"Width\" }). It makes a named value in the part. A number outside the limits is refused, and so is one that is not in `choices`. Declare sizes at the top of the script, each once, with the name and the number written in the call, so the app can change the number.",
        "declare function size(\n  name: string,\n  value: number,\n  limits?: {\n    /** The least it can be */\n    min?: number;\n    /** The most it can be */\n    max?: number;\n    /** The only numbers it can be, such as the sizes of a standard */\n    choices?: number[];\n    /** What to call it in messages, such as Width */\n    label?: string;\n  },\n): number;",
    ),
    ("part", "The part, and every command that builds or edits it.", "declare const part: Part;"),
    (
        "print",
        "Adds a line to what the run reports. `console.log` does the same.",
        "declare function print(...values: unknown[]): void;",
    ),
    ("console", "The same as `print`.", "declare const console: { log(...values: unknown[]): void };"),
];

/// One function's lines inside `interface Part`.
pub fn declaration(function: &Function) -> String {
    let mut out = String::new();
    comment(&mut out, &function.doc, "  ");
    let properties = function.input["properties"].as_object().is_some_and(|p| !p.is_empty());
    let required = function.input["required"].as_array().is_some_and(|r| !r.is_empty());
    let input = match (properties, required) {
        (false, _) => String::new(),
        (true, needed) => format!("input{}: {}", if needed { "" } else { "?" }, type_of(&function.input, 1)),
    };
    let _ = writeln!(out, "  {}({input}): {};", function.name, type_of(&function.result, 1));
    out
}

fn comment(out: &mut String, text: &str, indent: &str) {
    let text = text.replace("*/", "* /");
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            if !line.is_empty() && indent.len() + line.len() + word.len() > 95 {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        lines.push(line);
    }
    match lines.as_slice() {
        [] => {}
        [one] => {
            let _ = writeln!(out, "{indent}/** {one} */");
        }
        many => {
            let _ = writeln!(out, "{indent}/**");
            for line in many {
                let _ = writeln!(out, "{}", format!("{indent} * {line}").trim_end());
            }
            let _ = writeln!(out, "{indent} */");
        }
    }
}

/// A schema as a TypeScript type, inside `depth` levels of braces.
fn type_of(schema: &Value, depth: usize) -> String {
    if let Some(options) = schema["anyOf"].as_array() {
        let mut types: Vec<String> = Vec::new();
        for option in options {
            let one = type_of(option, depth);
            if !types.contains(&one) {
                types.push(one);
            }
        }
        return types.join(" | ");
    }
    if let Some(value) = schema.get("const") {
        return value.to_string();
    }
    if let Some(values) = schema["enum"].as_array() {
        return values.iter().map(Value::to_string).collect::<Vec<_>>().join(" | ");
    }
    match &schema["type"] {
        Value::Array(types) => {
            let mut each = Vec::new();
            for one in types {
                let mut single = schema.clone();
                single["type"] = one.clone();
                each.push(type_of(&single, depth));
            }
            each.join(" | ")
        }
        Value::String(name) => match name.as_str() {
            "string" => "string".into(),
            "number" | "integer" => "number".into(),
            "boolean" => "boolean".into(),
            "null" => "null".into(),
            "array" => {
                let item = type_of(&schema["items"], depth);
                if item.contains(" | ") || item.contains('{') { format!("Array<{item}>") } else { format!("{item}[]") }
            }
            "object" => object(schema, depth),
            _ => "unknown".into(),
        },
        _ => "unknown".into(),
    }
}

fn object(schema: &Value, depth: usize) -> String {
    let Some(properties) = schema["properties"].as_object().filter(|p| !p.is_empty()) else {
        return "Record<string, any>".into();
    };
    let required: Vec<&str> = schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let indent = "  ".repeat(depth + 1);
    let mut out = String::from("{\n");
    for (name, property) in properties {
        comment(&mut out, property["description"].as_str().unwrap_or_default(), &indent);
        let optional = if required.contains(&name.as_str()) { "" } else { "?" };
        let _ = writeln!(out, "{indent}{name}{optional}: {};", type_of(property, depth + 1));
    }
    if schema["additionalProperties"] == Value::Bool(true) {
        let _ = writeln!(out, "{indent}[more: string]: any;");
    }
    out.push_str(&"  ".repeat(depth));
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn schemas_read_as_typescript() {
        let chamfer = Function {
            name: "chamfer".into(),
            doc: "Chamfer edges.".into(),
            input: json!({"type":"object","properties":{
                "edges":{"type":"array","items":{"type":"string"},"description":"The edges"},
                "end":{"anyOf":[{"type":"null"},{"type":"string","enum":["a","b"]}]}
            },"required":["edges"]}),
            result: json!({"type":"object","properties":{"feature":{"type":["string","null"]}},"required":["feature"]}),
        };
        let text = declarations("Heading", &[chamfer]);
        for expected in [
            "/** Heading */",
            "  /** Chamfer edges. */\n  chamfer(input: {",
            "declare function version(number: 1): void;",
            "declare function size(\n  name: string,",
            "    /** The edges */\n    edges: string[];",
            "    end?: null | \"a\" | \"b\";",
            "    feature: string | null;\n  };",
        ] {
            assert!(text.contains(expected), "{expected}\n{text}");
        }
        crate::strip::strip(&text).expect("the declarations are TypeScript");
    }
}
