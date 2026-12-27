//! Runs a TypeScript program in a sandbox.
//!
//! A program reaches one object, `part`, whose functions the caller's [`Host`] answers,
//! and `print`. Nothing else is there: no network, no files, no timers and no other
//! program to load. [`Limits`] bounds its time, memory, call depth and commands.
//!
//! [`strip`] removes the types, [`edit`] changes a program's text and leaves the rest as written, [`engine`] runs what is left in QuickJS, [`process`] keeps
//! the engine where it can be stopped at any point, and [`declarations`] writes the `.d.ts` text of a host's functions from their JSON schemas.
//! A failure names the line of the program as it was written.

pub mod declarations;
mod depth;
pub mod edit;
pub mod engine;
#[cfg(not(target_arch = "wasm32"))]
pub mod process;
mod records;
mod steps;
pub mod strip;

pub use declarations::{Function, declarations};
pub use engine::{Finished, Host, Limits, Place, Reports};

/// What a program that its user stopped is told.
pub const CANCELLED: &str = "The script was cancelled.";

/// Why a program stopped, for people.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// What went wrong, in one or two sentences.
    pub message: String,
    /// The line of the program it went wrong on, from 1, when one is known.
    pub line: Option<u32>,
}

impl Failure {
    pub(crate) fn new(message: impl Into<String>, line: Option<u32>) -> Self {
        Self { message: message.into(), line }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.line {
            Some(line) => write!(f, "Line {line}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for Failure {}
