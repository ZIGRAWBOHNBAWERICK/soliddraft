//! Mates in the window and over MCP. What a mate means, how it solves and how it commits
//! are `soliddraft-assembly`'s (see `docs/mates.md`); this module holds the commands, the
//! Mate panel and the rows `model_summary` reports.

pub(crate) mod edit;
pub(crate) mod panel;
pub(crate) mod pick;
pub(crate) mod registry;
pub(crate) mod tools;
mod words;

pub use panel::{Draft, Family, MateAction, SlotMode, WidthMode, apply};
pub(crate) use panel::{follow, report};
pub use pick::MatePick;
pub(crate) use registry::timeline_params;
pub(crate) use words::{broken, reached, unchanged};
