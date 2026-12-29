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

use soliddraft_document::{DocRef, DocumentId};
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
}

/// Every generator, in the order the form lists them.
pub static GENERATORS: [Generator; 10] = [
    Generator {
        id: "bolt",
        title: "Hexagon head screw",
        standard: "ISO 4017",
        source: include_str!("../../generators/bolt.ts"),
    },
    Generator {
        id: "cap_screw",
        title: "Socket head screw",
        standard: "ISO 4762",
        source: include_str!("../../generators/cap-screw.ts"),
    },
    Generator {
        id: "nut",
        title: "Hexagon nut",
        standard: "ISO 4032",
        source: include_str!("../../generators/nut.ts"),
    },
    Generator {
        id: "washer",
        title: "Plain washer",
        standard: "ISO 7089",
        source: include_str!("../../generators/washer.ts"),
    },
    Generator {
        id: "bearing",
        title: "Ball bearing",
        standard: "ISO 15, 62 series",
        source: include_str!("../../generators/bearing.ts"),
    },
    Generator {
        id: "gear",
        title: "Spur gear",
        standard: "ISO 53 profile A",
        source: include_str!("../../generators/gear.ts"),
    },
    Generator {
        id: "spline_shaft",
        title: "Splined shaft",
        standard: "ISO 14",
        source: include_str!("../../generators/spline-shaft.ts"),
    },
    Generator {
        id: "spline_hub",
        title: "Splined hub",
        standard: "ISO 14",
        source: include_str!("../../generators/spline-hub.ts"),
    },
    Generator {
        id: "pulley",
        title: "XL belt pulley",
        standard: "ISO 19347",
        source: include_str!("../../generators/pulley.ts"),
    },
    Generator {
        id: "belt",
        title: "XL timing belt",
        standard: "ISO 19347",
        source: include_str!("../../generators/belt.ts"),
    },
];

/// The generator of this id.
pub fn get(id: &str) -> Option<&'static Generator> {
    GENERATORS.iter().find(|generator| generator.id == id)
}

impl Generator {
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
    /// The holes the screws panel has picked in this assembly ([`crate::screws`]).
    Holes(DocumentId),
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

/// The part the script of `generator` made, under the script's name.
fn named(state: &AppState, generator: &Generator, tried: &Tried) -> Result<Document, String> {
    let mut part = empty(state, generator.title);
    script::apply(&mut part, tried, &format!("{}.ts", generator.id), &format!("Make {}", generator.title), false)?;
    Ok(part)
}

/// The part `source`, the script of `generator` at some sizes, makes, before returning: for a
/// tool call. A page cannot run a script itself.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn make_now(state: &AppState, generator: &Generator, source: &str) -> Result<Document, String> {
    let empty = empty(state, generator.title);
    let how = script::How { fresh: true, quiet: true, ..script::How::default() };
    let tried = script::attempt(&empty, source, how, &script::alike(&empty), &|| false);
    named(state, generator, &tried.map_err(|failure| failure.message)?)
}

/// Takes what the script of a standard part came to: puts the part where it goes, or says in
/// the form why there is none.
pub(crate) fn ended(state: &mut AppState, placing: &Placing, tried: Result<Tried, Failure>) {
    let part = tried.map_err(|failure| failure.message).and_then(|tried| named(state, placing.generator, &tried));
    if let Into::Holes(id) = placing.into {
        return crate::screws::made(state, id, part);
    }
    let done = part.and_then(|part| match placing.into {
        Into::Tab => {
            state.generators.made = Some(Box::new(part));
            Ok(())
        }
        Into::Assembly(id) => insert(state, id, &part),
        Into::Holes(_) => Ok(()),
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

/// Saves a new part beside the open assembly, which has to be `assembly`, for it to place. An
/// assembly that is in no file yet holds the part until it is saved. The page has no folder:
/// there the file downloads too.
pub(crate) fn keep(state: &mut AppState, assembly: DocumentId, part: &Document) -> Result<(DocRef, Vec<u8>), String> {
    let session = state.assembly.session.as_ref().filter(|session| session.doc.id() == assembly);
    let session = session.ok_or("Its assembly was closed before the part was made, so it was not placed.")?;
    let bytes = part.model().to_bytes().map_err(|error| error.to_string())?;
    let path = match session.doc.path().and_then(Path::parent).filter(|_| !cfg!(target_arch = "wasm32")) {
        Some(folder) => {
            let path = free_path(folder, &part.file_name(), Path::exists);
            crate::platform::write_file(&path, &bytes)?;
            path
        }
        None => {
            let name = crate::assembly::members::free_name(state, &part.file_name());
            let files = [(name.clone(), bytes.clone())];
            if cfg!(target_arch = "wasm32") {
                crate::platform::write_file(Path::new(&name), &bytes)?;
                crate::assembly::hold_all(state, &files);
            } else {
                crate::assembly::members::hold_new(state, &files);
            }
            name.into()
        }
    };
    Ok((crate::assembly::reference(state, &path, &bytes)?, bytes))
}

/// Saves the part beside the assembly and places it there.
fn insert(state: &mut AppState, assembly: DocumentId, part: &Document) -> Result<(), String> {
    let (document, bytes) = keep(state, assembly, part)?;
    crate::assembly::place_there(state, document, &bytes)?;
    // It was built a moment ago, so checks, mates and measuring need not build it again.
    if let Some(session) = state.assembly.session.as_mut()
        && let Some(&placed) = session.components().last()
    {
        let definition = session.doc.table().definition(placed);
        let built = std::sync::Arc::new(std::sync::Mutex::new(part.model().fork()));
        session.doc.keep_exact(definition, built, &soliddraft_assembly::KernelSource::new(part.kernel().clone()));
    }
    Ok(())
}
