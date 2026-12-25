//! The sizes a script declares, read from its text and written back into it.

use serde_json::{Value, json};
use soliddraft_script::edit::{Call, Edits, Outline, What, outline};

/// One `size` line of a script.
#[derive(Clone, Debug, PartialEq)]
pub struct Size {
    /// The named value it makes.
    pub name: String,
    /// What people read.
    pub label: String,
    /// The number.
    pub value: f64,
    /// The least and the most it can be, where the script says.
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// The only numbers it can be, or none for any.
    pub choices: Vec<f64>,
}

/// The `size` calls of a script, each with its name.
fn calls(outline: &Outline) -> impl Iterator<Item = (&Call, String)> {
    outline.calls.iter().filter(|call| call.name == "size").filter_map(|call| {
        let name = call.arguments.first()?.plain()?;
        Some((call, name.as_str()?.to_owned()))
    })
}

/// The sizes a script declares, in the order of its text. A number the program works out is
/// no size, and a limit it works out is not known here.
pub fn declared(source: &str) -> Result<Vec<Size>, String> {
    let outline = outline(source).map_err(|failure| failure.message)?;
    let read = |(call, name): (&Call, String)| {
        let value = call.arguments.get(1)?.plain()?.as_f64()?;
        let limits = call.arguments.get(2).and_then(|limits| limits.plain()).unwrap_or(Value::Null);
        let label = limits["label"].as_str().unwrap_or(&name).to_owned();
        let choices = limits["choices"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
        let (min, max) = (limits["min"].as_f64(), limits["max"].as_f64());
        Some(Size { name, label, value, min, max, choices })
    };
    Ok(calls(&outline).filter_map(read).collect())
}

/// The script with these numbers where it declares its sizes. All else stays as it is.
pub fn with_sizes(source: &str, sizes: &[Size]) -> Result<String, String> {
    let outline = outline(source).map_err(|failure| failure.message)?;
    let mut edits = Edits::new(source, &outline, |_| false);
    for (call, name) in calls(&outline) {
        let Some(size) = sizes.iter().find(|size| size.name == name) else { continue };
        let number = call.arguments.get(1).ok_or_else(|| format!("{} has no number in the script.", size.label))?;
        edits
            .change(number, &[(Vec::new(), What::Is(json!(size.value)))])
            .map_err(|_| format!("The script works out {}, so it can't be set.", size.label))?;
    }
    edits.apply().ok_or_else(|| "The sizes can't be written in the script.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_read_from_the_text_and_written_into_it() {
        let source = "version(1); // kept\nconst d = size(\"d\", 8, { choices: [8, 10], label: \"Thread\" });\nconst l = size('l', 30.5 /* mm */, { min: 4 });\nconst part2 = 3;\n";
        let mut sizes = declared(source).unwrap();
        let read: Vec<_> = sizes.iter().map(|s| (s.label.as_str(), s.value, s.min, s.max, s.choices.len())).collect();
        assert_eq!(read, [("Thread", 8.0, None, None, 2), ("l", 30.5, Some(4.0), None, 0)]);
        assert_eq!(with_sizes(source, &sizes).unwrap(), source, "the same numbers change nothing");
        (sizes[0].value, sizes[1].value) = (10.0, 42.25);
        let changed = with_sizes(source, &sizes).unwrap();
        assert_eq!(changed, source.replace("8, { choices", "10, { choices").replace("30.5", "42.25"));
        assert_eq!(declared(&changed).unwrap(), sizes);
    }

    #[test]
    fn every_generator_declares_its_sizes() {
        for generator in &super::super::GENERATORS {
            let sizes = generator.sizes();
            assert!(!sizes.is_empty(), "{}", generator.id);
            for size in &sizes {
                assert_ne!(size.label, size.name, "{} {} has no words for people", generator.id, size.name);
                assert!(
                    size.choices.is_empty() || size.choices.contains(&size.value),
                    "{} {}",
                    generator.id,
                    size.name
                );
            }
        }
    }
}
