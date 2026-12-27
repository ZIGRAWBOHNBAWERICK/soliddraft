//! SolidDraft's assistant, independent of the interface.
//!
//! - [`service`]: the services a person can connect, with their addresses, key pages and models.
//! - [`provider`]: the app-owned [`Provider`] trait, with [`HttpProvider`] for every service;
//!   [`MockProvider`] replays recorded streams.
//! - [`formats`]: the request and stream formats the services speak, each to and from the one
//!   shape a conversation is kept in.
//! - [`http`]: the requests, from a thread on the desktop and with `fetch` in the browser;
//!   [`stop`] ends one wherever it is.
//! - [`connect`]: tries a key and reads what it opens; [`trouble`] says what went wrong.
//! - [`choice`]: which service, key and model to use, from the settings, the environment
//!   and the keys present.
//! - [`conversation`]: the agent loop. It sends the user's text, streams the reply, runs the
//!   tool calls the model makes against a [`ToolHost`] and loops until the model is done.
//! - [`tools`]: tool definitions and the schema check every tool input passes before it runs.
//! - [`mcp`]: the same tools served over the Model Context Protocol, on stdio or HTTP.
//! - [`relay`]: a provider on a server, for a site that lends its visitors its own key.
//! - [`key`]: each service's API key, from the environment or this device, never logged.
//! - [`live`]: whether this process may use those keys and reach the services; tests may not.
//!
//! The crate knows nothing about documents or kernels. The app implements [`ToolHost`] over its
//! command layer, so the assistant, an MCP client and the ribbon all run the same commands.

pub mod choice;
pub mod connect;
pub mod conversation;
pub mod environment;
pub mod formats;
pub mod http;
pub mod key;
pub mod live;
pub mod mcp;
pub mod provider;
pub mod relay;
pub mod service;
pub mod sse;
pub mod stop;
pub mod tools;
pub mod trouble;
pub mod wire;

pub use choice::{AssistantSettings, Choice, NoProvider};
pub use conversation::{ChatEvent, Conversation, ConversationConfig};
pub use key::{ApiKey, KeySource};
pub use provider::{
    Delivery, HttpProvider, MockProvider, MockTurn, Provider, ProviderError, ProviderResponse, StreamEvent,
};
pub use service::{Model, ProviderKind};
pub use tools::{Caller, ToolHost, ToolOutput, ToolSpec};
pub use wire::{Message, Role};

/// The model the assistant uses on the Anthropic API unless told otherwise.
pub const DEFAULT_MODEL: &str = "claude-opus-5-6";

/// The model the assistant uses on OpenRouter unless told otherwise: the same
/// model as [`DEFAULT_MODEL`], under its id in `GET https://openrouter.ai/api/v1/models`.
pub const OPENROUTER_DEFAULT_MODEL: &str = "anthropic/claude-opus-5.6";
