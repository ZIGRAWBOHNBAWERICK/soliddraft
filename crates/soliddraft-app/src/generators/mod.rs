//! Standard parts: scripts that come with the app, each with its sizes as inputs.
//!
//! A generator is an ordinary script of [`crate::script`]: its `size` lines are what its form
//! asks for, and its standard's table is in its text. Placing one writes the chosen numbers
//! into that text and runs it from nothing beside the window. What comes of it is an ordinary
//! part that keeps its script, so its sizes change afterwards as those of any such part do. The
//! script names the part, with its size, so its name follows them too.
//!
//! In the part workspace the new part opens in a tab. In an assembly it is saved beside the
//! assembly and placed in it.

pub mod panel;
pub(crate) mod registry;
pub mod sizes;

use std::path::{Path, PathBuf};

use soliddraft_document::DocumentId;
use soliddraft_script::Failure;

use crate::document::Document;
use crate::script::job::{self, Task, Whose};
use crate::script::{self, Tried};
use crate::state::{AppState, NoteKind};
use sizes::{Size, declared, with_sizes};

/// A script that makes one family of standard parts.
#[derive(Clone, Copy, Debug)]
pub struct Generator {
    /// Its name for agents and for the part's script file.
    pub id: &'static str,
    /// What the user picks, and what the part is called.
    pub title: &'static str,
    /// The standard its sizes are from.
    pub standard: &'static str,
    /// The script.
    pub source: &'static str,
    /// Which of its sizes the app can save as STEP.
    pub step: Step,
}

/// Which sizes of a standard part the app can save as STEP.
#[derive(Clone, Copy, Debug)]
pub enum Step {
    /// Every size.
    Saves,
    /// Sizes up to this number of this size. Past it an export reaches its work allowance.
    UpTo(&'static str, f64),
    /// No size yet: the engine does not write these faces to STEP.
    Waits,
}

/// Every generator, in the order the form lists them.
pub static GENERATORS: [Generator; 9] = [
    Generator {
        id: "bolt",
        title: "Hexagon head screw",
        standard: "ISO 4017",
        source: include_str!("../../generators/bolt.ts"),
        step: Step::Saves,
    },
    Generator {
        id: "nut",
        title: "Hexagon nut",
        standard: "ISO 4032",
        source: include_str!("../../generators/nut.ts"),
        step: Step::Saves,
    },
    Generator {
        id: "washer",
        title: "Plain washer",
        standard: "ISO 7089",
        source: include_str!("../../generators/washer.ts"),
        step: Step::Saves,
    },
    Generator {
        id: "bearing",
        title: "Ball bearing",
        standard: "ISO 15, 62 series",
        source: include_str!("../../generators/bearing.ts"),
        step: Step::Saves,
    },
    Generator {
        id: "gear",
        title: "Spur gear",
        standard: "ISO 53 profile A",
        source: include_str!("../../generators/gear.ts"),
        step: Step::Waits,
    },
    Generator {
        id: "spline_shaft",
        title: "Splined shaft",
        standard: "ISO 14",
        source: include_str!("../../generators/spline-shaft.ts"),
        step: Step::Saves,
    },
    Generator {
        id: "spline_hub",
        title: "Splined hub",
        standard: "ISO 14",
        source: include_str!("../../generators/spline-hub.ts"),
        step: Step::Saves,
    },
    Generator {
        id: "pulley",
        title: "XL belt pulley",
        standard: "ISO 19347",
        source: include_str!("../../generators/pulley.ts"),
        step: Step::UpTo("teeth", 53.0),
    },
    Generator {
        id: "belt",
        title: "XL timing belt",
        standard: "ISO 19347",
        source: include_str!("../../generators/belt.ts"),
        step: Step::UpTo("teeth", 95.0),
    },
];

/// The generator of this id.
pub fn get(id: &str) -> Option<&'static Generator> {
    GENERATORS.iter().find(|generator| generator.id == id)
}

impl Generator {
    /// What the form says when a part of these sizes can't be saved as STEP yet.
    pub fn step_note(&self, sizes: &[Size]) -> Option<&'static str> {
        match self.step {
            Step::Saves => None,
            Step::UpTo(name, most) => sizes
                .iter()
                .any(|size| size.name == name && size.value > most)
                .then_some("STEP export of this size is coming soon."),
            Step::Waits => Some("STEP export of this part is coming soon."),
        }
    }

    /// The sizes its script declares, at the numbers written there.
    pub fn sizes(&self) -> Vec<Size> {
        declared(self.source).unwrap_or_default()
    }

    /// One line on it, for whoever asks what a script can start from.
    pub(crate) fn line(&self) -> String {
        let sizes: Vec<String> = self.sizes().iter().map(|size| format!("{} {}", size.name, size.value)).collect();
        format!("{STANDARD_PART}{}: {}, {}. Sizes: {}", self.id, self.title, self.standard, sizes.join(", "))
    }
}

/// What stands before a generator's id where functions are asked for by name.
pub(crate) const STANDARD_PART: &str = "standard_part.";

/// What the app remembers about standard parts.
#[derive(Default)]
pub struct State {
    /// The form.
    pub panel: panel::Panel,
    /// A part that was made for a tab of its own, until the window opens it.
    pub(crate) made: Option<Box<Document>>,
}

/// Where a new part goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Into {
    /// A tab of its own.
    Tab,
    /// The open assembly, which this is.
    Assembly(DocumentId),
}

impl Into {
    /// The document the user works in.
    fn now(state: &AppState) -> Self {
        let session = state.assembly.session.as_ref().filter(|_| state.assembly.active);
        session.map_or(Into::Tab, |session| Into::Assembly(session.doc.id()))
    }
}

/// A standard part that is being made.
#[derive(Clone, Debug)]
pub(crate) struct Placing {
    pub(crate) generator: &'static Generator,
    pub(crate) into: Into,
}

/// An empty part with this name, on the kernel of the open one.
pub(crate) fn empty(state: &AppState, name: &str) -> Document {
    Document::new(name, state.doc.kernel().clone())
}

/// Starts making the part the form describes.
pub fn place(state: &mut AppState) {
    let generator = state.generators.panel.generator;
    let placing = Placing { generator, into: Into::now(state) };
    let started = with_sizes(generator.source, &state.generators.panel.sizes).and_then(|source| {
        // An assembly that has this part already gets one more of it, not a second part.
        if matches!(placing.into, Into::Assembly(_)) && crate::assembly::place_again(state, &source)? {
            state.generators.panel.close();
            return Ok(());
        }
        job::start(state, Task::Place { source }, Whose::Place(Box::new(placing)))
    });
    state.generators.panel.failed = started.err();
}

/// Takes what the script of a standard part came to: puts the part where it goes, or says in
/// the form why there is none.
pub(crate) fn ended(state: &mut AppState, placing: &Placing, tried: Result<Tried, Failure>) {
    let done = tried.map_err(|failure| failure.message).and_then(|tried| {
        let mut part = empty(state, placing.generator.title);
        let (file, label) = (format!("{}.ts", placing.generator.id), format!("Make {}", placing.generator.title));
        script::apply(&mut part, &tried, &file, &label, false)?;
        match placing.into {
            Into::Tab => {
                state.generators.made = Some(Box::new(part));
                Ok(())
            }
            Into::Assembly(id) => insert(state, id, &part),
        }
    });
    match done {
        Ok(()) => state.generators.panel.close(),
        Err(why) => {
            state.note(format!("{}: {why}", placing.generator.title), NoteKind::Error);
            state.generators.panel.failed = Some(why);
        }
    }
}

/// The first file name in `folder` that is free for a part called `name`.
fn free_path(folder: &Path, name: &str, taken: impl Fn(&Path) -> bool) -> PathBuf {
    let file = |name: &str| folder.join(format!("{name}.{}", crate::file::EXTENSION));
    let numbered = (2..).map(|n| file(&format!("{name} ({n})")));
    std::iter::once(file(name)).chain(numbered).find(|path| !taken(path)).expect("names do not run out")
}

/// Saves the part beside the assembly and places it there. The page has no folder: there the
/// file downloads and the assembly holds the part.
fn insert(state: &mut AppState, assembly: DocumentId, part: &Document) -> Result<(), String> {
    let session = state.assembly.session.as_ref().filter(|session| session.doc.id() == assembly);
    let session = session.ok_or("Its assembly was closed before the part was made, so it was not placed.")?;
    let bytes = part.model().to_bytes().map_err(|error| error.to_string())?;
    if cfg!(target_arch = "wasm32") {
        let held = |path: &Path| state.assembly.held.iter().any(|other| other.path.as_deref() == Some(path));
        let path = free_path(Path::new(""), &part.file_name(), held);
        let name = path.to_string_lossy().into_owned();
        crate::platform::write_file(&path, &bytes)?;
        crate::assembly::insert_bytes(state, vec![(name, bytes)]);
        return Ok(());
    }
    let path = match session.doc.path().and_then(Path::parent) {
        Some(folder) => free_path(folder, &part.file_name(), Path::exists),
        None => {
            let name = format!("{}.{}", part.file_name(), crate::file::EXTENSION);
            let asked = crate::platform::save_path("Save part", "SolidDraft part", crate::file::EXTENSION, &name);
            crate::file::with_extension(&asked.ok_or("An assembly places parts from files, so the part needs one.")?)
        }
    };
    crate::platform::write_file(&path, &bytes)?;
    crate::assembly::insert_file(state, path);
    Ok(())
}
