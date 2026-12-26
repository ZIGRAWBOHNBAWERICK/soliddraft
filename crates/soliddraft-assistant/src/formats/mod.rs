//! The formats the services speak. A conversation is kept in one shape, the content blocks of
//! [`crate::wire`]; each format writes that shape as its own request and reads its own event
//! stream back into it. The conversation, the tools, the proposals and stopping therefore
//! work the same on every service.
//!
//! Some services want what they said back exactly: encrypted thinking, or a signature beside
//! a tool call. A block keeps that under [`KEPT`], and only the format that made it reads it.

mod chat;
mod interactions;
mod responses;

use crate::service::{Model, ProviderKind};
use crate::wire::{Accumulator, ChatRequest, Message, ProviderResponse, StreamError, StreamEvent, block_type};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};

/// How a service is spoken to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Api {
    /// Anthropic's Messages, which OpenRouter and OpenCode also take.
    Messages,
    /// OpenAI's Responses, which its newest models need for tools.
    Responses,
    /// Chat completions, which most other services and local programs take.
    Chat,
    /// Gemini's Interactions, which Google recommends for new work.
    Interactions,
}

impl Api {
    /// The path after the service's address.
    pub(crate) fn path(self) -> &'static str {
        match self {
            Api::Messages => "/messages",
            Api::Responses => "/responses",
            Api::Chat => "/chat/completions",
            Api::Interactions => "/interactions",
        }
    }

    /// What OpenCode's list calls it.
    pub(crate) fn listed_as(self) -> &'static str {
        match self {
            Api::Messages => "messages",
            Api::Responses => "responses",
            Api::Chat => "chat-completions",
            Api::Interactions => "interactions",
        }
    }

    /// The body of a streamed request.
    pub fn body(self, kind: ProviderKind, model: &Model, request: &ChatRequest) -> Value {
        let told;
        let request = if model.images {
            request
        } else {
            told = without_pictures(request);
            &told
        };
        match self {
            Api::Messages => crate::wire::request_body(kind, model, request),
            Api::Responses => responses::body(model, request),
            Api::Chat => chat::body(model, request),
            Api::Interactions => interactions::body(model, request),
        }
    }

    /// A reader for the reply's event stream.
    pub fn reader(self) -> Box<dyn StreamReader> {
        match self {
            Api::Messages => Box::new(Accumulator::default()),
            Api::Responses => Box::new(responses::Reader::default()),
            Api::Chat => Box::new(chat::Reader::default()),
            Api::Interactions => Box::new(interactions::Reader::default()),
        }
    }
}

/// Turns one format's event stream into a [`ProviderResponse`].
pub trait StreamReader {
    /// Feeds one event. Returns what is worth showing, or the stream's error.
    fn feed(&mut self, event: &str, data: &str) -> Result<Vec<StreamEvent>, StreamError>;
    /// Whether the reply is complete and nothing more is wanted.
    fn done(&self) -> bool;
    /// Whether a stream that ends now ended properly.
    fn complete(&self) -> bool {
        self.done()
    }
    /// Whether any of the reply arrived yet.
    fn has_content(&self) -> bool;
    /// The response so far.
    fn finish(self: Box<Self>) -> ProviderResponse;
}

/// The block field that holds a format's own item, to send back exactly as it came.
pub const KEPT: &str = "kept";

/// The item this format kept in a block.
fn kept(block: &Value, api: Api) -> Option<&Value> {
    let kept = block.get(KEPT)?;
    (kept["api"] == json!(api)).then(|| &kept["item"])
}

fn keep(mut block: Value, api: Api, item: Value) -> Value {
    block[KEPT] = json!({ "api": api, "item": item });
    block
}

/// A block that only holds something to send back, such as encrypted thinking.
fn only_kept(api: Api, item: Value) -> Value {
    keep(json!({ "type": KEPT }), api, item)
}

/// The conversation without what only the model that wrote it can read, for another model to
/// go on from: the words, the tool calls and their results stay. Each service has its own rule
/// for a call's id, and some give the same one twice, so every call gets a new one.
pub fn for_another_model(messages: &mut Vec<Message>) {
    // The calls that wait for their result, by the id they had.
    let mut waiting: HashMap<String, VecDeque<String>> = HashMap::new();
    for message in messages.iter_mut() {
        message.content.retain(|b| match block_type(b) {
            // Claude refuses words that are only space.
            "text" => b["text"].as_str().is_some_and(|text| !text.trim().is_empty()),
            kind => matches!(kind, "tool_use" | "tool_result"),
        });
        for block in &mut message.content {
            if let Some(fields) = block.as_object_mut() {
                fields.remove(KEPT);
            }
            let had = |field: &str| block[field].as_str().unwrap_or_default().to_owned();
            match block_type(block) {
                "tool_use" => {
                    let new = crate::key::call_id();
                    waiting.entry(had("id")).or_default().push_back(new.clone());
                    block["id"] = json!(new);
                }
                "tool_result" => {
                    let new = waiting.get_mut(&had("tool_use_id")).and_then(VecDeque::pop_front);
                    block["tool_use_id"] = json!(new.unwrap_or_else(crate::key::call_id));
                }
                _ => {}
            }
        }
    }
    messages.retain(|m| !m.content.is_empty());
}

/// The request for a model that cannot be shown pictures, with a word where each one was.
fn without_pictures(request: &ChatRequest) -> ChatRequest {
    let mut request = request.clone();
    for block in request.messages.iter_mut().flat_map(|m| &mut m.content) {
        if block_type(block) == "tool_result"
            && let (text, Some(_)) = result_parts(block)
        {
            block["content"] = json!(format!("{text}\n{NO_PICTURE}"));
        }
    }
    request
}

/// A tool result's text and its picture.
fn result_parts(block: &Value) -> (String, Option<&str>) {
    match &block["content"] {
        Value::String(text) => (text.clone(), None),
        parts => {
            let parts = parts.as_array().map(Vec::as_slice).unwrap_or_default();
            let text = parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n");
            (text, parts.iter().find_map(|p| p["source"]["data"].as_str()))
        }
    }
}

/// Said in place of a picture the model cannot be shown.
const NO_PICTURE: &str = "(The tool also made a picture, which this model cannot be shown.)";

/// The most tokens to ask for: what the conversation allows, or less when the model makes less.
pub(crate) fn output_limit(model: &Model, request: &ChatRequest) -> u64 {
    u64::from(request.max_tokens).min(model.output.unwrap_or(u64::MAX))
}

/// A tool call whose input is still arriving, by its place in the reply.
struct OpenCall {
    /// The block it becomes.
    block: usize,
    /// Its input so far.
    raw: String,
}

/// Puts a finished tool call's input in its block. Input that is not an object of JSON is
/// kept as text, for the model to be told.
fn close_call(response: &mut ProviderResponse, call: &OpenCall) {
    let raw = call.raw.trim();
    match if raw.is_empty() { Ok(json!({})) } else { serde_json::from_str::<Value>(raw) } {
        Ok(input) => response.content[call.block]["input"] = input,
        Err(_) => response.invalid_inputs.push((call.block, call.raw.clone())),
    }
}

fn parse(data: &str) -> Result<Value, StreamError> {
    serde_json::from_str(data)
        .map_err(|e| StreamError { kind: "protocol_error".into(), message: format!("bad event data: {e}") })
}

fn stream_error(error: &Value) -> StreamError {
    let text = |v: &Value| v.as_str().map(str::to_owned).or_else(|| v.as_i64().map(|n| n.to_string()));
    StreamError {
        kind: text(&error["code"]).or_else(|| text(&error["type"])).unwrap_or_else(|| "error".into()),
        message: text(&error["message"]).unwrap_or_default(),
    }
}
