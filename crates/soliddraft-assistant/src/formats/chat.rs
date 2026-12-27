//! Chat completions, for OpenCode's open models and for any other address: hosted services,
//! and programs such as Ollama and LM Studio on the person's own computer.
//!
//! These vary in small ways, so the reader takes what they have in common: a tool call may
//! come whole or in pieces, with or without an id or a place, and the stream may end with
//! `[DONE]` or just end.

use super::{Api, OpenCall, StreamReader, close_call, keep, kept, only_kept, parse, result_parts, stream_error};
use crate::service::Model;
use crate::wire::{ChatRequest, ProviderResponse, Role, StreamError, StreamEvent, block_type, text_block};
use serde_json::{Value, json};

/// Where a model's thinking arrives. Models that think want it back during a tool call.
const THINKING: [&str; 2] = ["reasoning_content", "reasoning"];

pub(super) fn body(model: &Model, request: &ChatRequest) -> Value {
    let mut messages = vec![json!({ "role": "system", "content": request.system })];
    for message in &request.messages {
        match message.role {
            Role::User => user(&message.content, &mut messages),
            Role::Assistant => messages.extend(assistant(&message.content)),
        }
    }
    // Plain text goes as a string, which every one of these services takes.
    for message in &mut messages {
        let words = message["content"].as_array().and_then(|parts| {
            let words: Option<Vec<&str>> = parts.iter().map(|p| p["text"].as_str()).collect();
            Some(words?.join("\n\n"))
        });
        if let Some(words) = words {
            message["content"] = json!(words);
        }
    }
    let tools: Vec<Value> = request
        .tools
        .iter()
        .map(|t| {
            let function = json!({ "name": t.name, "description": t.description, "parameters": t.input_schema });
            json!({ "type": "function", "function": function })
        })
        .collect();
    let mut body = json!({
        "model": model.sent_id(),
        "messages": messages,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if !tools.is_empty() {
        body["tools"] = json!(tools);
    }
    // An unlisted model's limit is its own affair: asking for more than it has is an error.
    if model.output.is_some() {
        body["max_tokens"] = json!(super::output_limit(model, request));
    }
    body
}

fn user(content: &[Value], messages: &mut Vec<Value>) {
    let mut said = Vec::new();
    for block in content {
        if block_type(block) == "tool_result" {
            let (text, picture) = result_parts(block);
            said.extend(picture.map(
                |png| json!({ "type": "image_url", "image_url": { "url": format!("data:image/png;base64,{png}") } }),
            ));
            messages.push(json!({ "role": "tool", "tool_call_id": block["tool_use_id"], "content": text }));
        } else if let Some(text) = block["text"].as_str() {
            said.push(json!({ "type": "text", "text": text }));
        }
    }
    if said.is_empty() {
        return;
    }
    // Some models want the two sides to take turns, so what follows a reply that was left out
    // joins what the person said before it.
    if let Some(last) = messages.last_mut().filter(|m| m["role"] == "user")
        && let Some(parts) = last["content"].as_array_mut()
    {
        parts.extend(said);
        return;
    }
    messages.push(json!({ "role": "user", "content": said }));
}

/// The model's reply. One that was only thinking said nothing, and these services refuse a
/// reply without words or calls, so it is left out.
fn assistant(content: &[Value]) -> Option<Value> {
    let mut message = json!({ "role": "assistant", "content": null });
    let text: String = content.iter().filter(|b| block_type(b) == "text").filter_map(|b| b["text"].as_str()).collect();
    if !text.is_empty() {
        message["content"] = json!(text);
    }
    let calls: Vec<Value> = content
        .iter()
        .filter(|b| block_type(b) == "tool_use")
        .map(|b| {
            let mut call = kept(b, Api::Chat).cloned().unwrap_or_else(|| json!({}));
            call["id"] = b["id"].clone();
            call["type"] = json!("function");
            call["function"] = json!({ "name": b["name"], "arguments": b["input"].to_string() });
            call
        })
        .collect();
    if calls.is_empty() && text.is_empty() {
        return None;
    }
    if !calls.is_empty() {
        message["tool_calls"] = json!(calls);
    }
    for item in content.iter().filter(|b| block_type(b) == super::KEPT).filter_map(|b| kept(b, Api::Chat)) {
        for (field, thinking) in item.as_object().into_iter().flatten() {
            message[field] = thinking.clone();
        }
    }
    Some(message)
}

#[derive(Default)]
pub(super) struct Reader {
    response: ProviderResponse,
    text: Option<usize>,
    thinking: Option<(&'static str, String)>,
    /// The calls in the order they came, with the place the service gave each.
    calls: Vec<(Option<u64>, OpenCall)>,
    done: bool,
}

impl Reader {
    /// The call a piece belongs to: the one at its place, or a new one when the piece names one.
    fn call_for(&mut self, piece: &Value) -> Option<(usize, bool)> {
        let place = piece["index"].as_u64();
        let id = piece["id"].as_str().filter(|id| !id.is_empty());
        let name = piece["function"]["name"].as_str().filter(|n| !n.is_empty());
        let at = match place {
            Some(_) => self.calls.iter().rposition(|(p, _)| *p == place),
            None if name.is_none() => self.calls.len().checked_sub(1),
            None => None,
        };
        // Some services give every call the same place, and tell them apart by id. Only a piece
        // that names a tool begins one: the rest go on, whatever id they carry.
        let same =
            |i: &usize| name.is_none() || id.is_none_or(|id| self.response.content[self.calls[*i].1.block]["id"] == id);
        if let Some(at) = at.filter(same) {
            return Some((at, false));
        }
        let name = name?;
        // A program that gives no id gets one no other call in the conversation has.
        let id = id.map_or_else(crate::key::call_id, str::to_owned);
        let mut block = json!({ "type": "tool_use", "id": id, "name": name, "input": {} });
        // Gemini behind this format puts its signature here, and wants it back.
        if let Some(extra) = piece.get("extra_content") {
            block = keep(block, Api::Chat, json!({ "extra_content": extra }));
        }
        self.response.content.push(block);
        self.calls.push((place, OpenCall { block: self.response.content.len() - 1, raw: String::new() }));
        Some((self.calls.len() - 1, true))
    }
}

impl StreamReader for Reader {
    fn feed(&mut self, _: &str, data: &str) -> Result<Vec<StreamEvent>, StreamError> {
        if data.trim() == "[DONE]" {
            self.done = true;
            return Ok(Vec::new());
        }
        let v = parse(data)?;
        if !v["error"].is_null() {
            return Err(stream_error(&v["error"]));
        }
        for (field, to) in [("id", &mut self.response.id), ("model", &mut self.response.model)] {
            if let Some(text) = v[field].as_str().filter(|_| to.is_empty()) {
                *to = text.to_owned();
            }
        }
        if let Some(tokens) = v["usage"]["prompt_tokens"].as_u64() {
            let cached = v["usage"]["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or_default();
            self.response.usage.cache_read_input_tokens = cached;
            self.response.usage.input_tokens = tokens.saturating_sub(cached);
            self.response.usage.output_tokens = v["usage"]["completion_tokens"].as_u64().unwrap_or_default();
        }
        let mut out = Vec::new();
        let choice = &v["choices"][0];
        let delta = &choice["delta"];
        if let Some((field, more)) = THINKING.into_iter().find_map(|f| Some((f, delta[f].as_str()?))) {
            self.thinking.get_or_insert((field, String::new())).1.push_str(more);
        }
        if let Some(text) = delta["content"].as_str().filter(|t| !t.is_empty()) {
            let at = *self.text.get_or_insert_with(|| {
                self.response.content.push(text_block(""));
                self.response.content.len() - 1
            });
            crate::wire::append(&mut self.response.content[at], "text", text);
            out.push(StreamEvent::TextDelta(text.to_owned()));
        }
        for piece in delta["tool_calls"].as_array().into_iter().flatten() {
            let Some((at, new)) = self.call_for(piece) else { continue };
            let call = &mut self.calls[at].1;
            if new {
                let block = &self.response.content[call.block];
                let field = |f: &str| block[f].as_str().unwrap_or_default().to_owned();
                out.push(StreamEvent::ToolUseStarted { index: call.block, id: field("id"), name: field("name") });
            }
            match &piece["function"]["arguments"] {
                Value::String(more) => call.raw.push_str(more),
                Value::Null => {}
                whole => call.raw = whole.to_string(),
            }
            out.push(StreamEvent::ToolInputDelta { index: call.block, bytes: call.raw.len() });
        }
        if let Some(why) = choice["finish_reason"].as_str() {
            let stop = match why {
                "length" => "max_tokens",
                "content_filter" => "refusal",
                _ if !self.calls.is_empty() => "tool_use",
                _ => "end_turn",
            };
            self.response.stop_reason = Some(stop.into());
        }
        Ok(out)
    }

    fn done(&self) -> bool {
        self.done
    }

    fn complete(&self) -> bool {
        self.done || self.response.stop_reason.is_some()
    }

    fn has_content(&self) -> bool {
        !self.response.content.is_empty()
    }

    fn finish(mut self: Box<Self>) -> ProviderResponse {
        for (_, call) in &self.calls {
            close_call(&mut self.response, call);
        }
        if let Some((field, thinking)) = self.thinking.filter(|(_, t)| !t.is_empty()) {
            self.response.content.push(only_kept(Api::Chat, json!({ field: thinking })));
        }
        self.response
    }
}
