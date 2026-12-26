//! OpenAI's Responses, which its newest models need to use tools. Nothing is stored on the
//! service: each request carries the whole conversation, with the model's thinking encrypted.

use super::{
    Api, NO_PICTURE, OpenCall, StreamReader, close_call, keep, kept, only_kept, parse, result_parts, stream_error,
};
use crate::service::Model;
use crate::wire::{ChatRequest, ProviderResponse, Role, StreamError, StreamEvent, block_type, text_block};
use serde_json::{Value, json};

pub(super) fn body(model: &Model, request: &ChatRequest) -> Value {
    let mut input = Vec::new();
    for message in &request.messages {
        for block in &message.content {
            if let Some(item) = kept(block, Api::Responses) {
                input.push(item.clone());
                continue;
            }
            match (block_type(block), message.role) {
                ("text", Role::User) => {
                    input.push(json!({ "role": "user", "content": [{ "type": "input_text", "text": block["text"] }] }));
                }
                ("text", Role::Assistant) => {
                    let content = json!([{ "type": "output_text", "text": block["text"] }]);
                    input.push(json!({ "type": "message", "role": "assistant", "content": content }));
                }
                ("tool_use", _) => input.push(json!({
                    "type": "function_call",
                    "call_id": block["id"],
                    "name": block["name"],
                    "arguments": block["input"].to_string(),
                })),
                ("tool_result", _) => {
                    let (text, picture) = result_parts(block);
                    let output = match picture {
                        Some(png) if model.images => json!([
                            { "type": "input_text", "text": text },
                            { "type": "input_image", "image_url": format!("data:image/png;base64,{png}") },
                        ]),
                        Some(_) => json!(format!("{text}\n{NO_PICTURE}")),
                        None => json!(text),
                    };
                    input.push(
                        json!({ "type": "function_call_output", "call_id": block["tool_use_id"], "output": output }),
                    );
                }
                _ => {}
            }
        }
    }
    // Strict tools must require every field, and many of these leave some out. The app checks
    // every input against the same schema before a tool runs.
    let tools: Vec<Value> = request
        .tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "name": t.name,
                "description": t.description,
                "parameters": t.input_schema,
                "strict": false,
            })
        })
        .collect();
    let mut body = json!({
        "model": model.sent_id(),
        "instructions": request.system,
        "input": input,
        "store": false,
        "include": ["reasoning.encrypted_content"],
        "max_output_tokens": super::output_limit(model, request),
        "stream": true,
    });
    if !tools.is_empty() {
        body["tools"] = json!(tools);
    }
    if model.effort {
        body["reasoning"] = json!({ "effort": request.effort });
    }
    body
}

#[derive(Default)]
pub(super) struct Reader {
    response: ProviderResponse,
    /// The service's item number, and the block it became.
    items: Vec<(u64, OpenCall)>,
    done: bool,
}

impl Reader {
    fn at(&mut self, item: &Value) -> Option<&mut OpenCall> {
        let item = item.as_u64()?;
        self.items.iter_mut().find(|(i, _)| *i == item).map(|(_, call)| call)
    }

    fn add(&mut self, item: &Value, block: Value) -> usize {
        self.response.content.push(block);
        let block = self.response.content.len() - 1;
        self.items.push((item.as_u64().unwrap_or(u64::MAX), OpenCall { block, raw: String::new() }));
        block
    }

    fn end(&mut self, v: &Value) {
        let response = &v["response"];
        for (field, to) in [("id", &mut self.response.id), ("model", &mut self.response.model)] {
            if let Some(text) = response[field].as_str() {
                *to = text.to_owned();
            }
        }
        let count = |v: &Value| v.as_u64().unwrap_or_default();
        let usage = &response["usage"];
        let cached = count(&usage["input_tokens_details"]["cached_tokens"]);
        self.response.usage.cache_read_input_tokens = cached;
        self.response.usage.input_tokens = count(&usage["input_tokens"]).saturating_sub(cached);
        self.response.usage.output_tokens = count(&usage["output_tokens"]);
        let calls = self.response.content.iter().any(|b| block_type(b) == "tool_use");
        let stop = match response["incomplete_details"]["reason"].as_str() {
            Some("content_filter") => "refusal",
            Some(_) => "max_tokens",
            None if self.response.stop_reason.is_some() => "refusal",
            None if calls => "tool_use",
            None => "end_turn",
        };
        self.response.stop_reason = Some(stop.into());
        self.done = true;
    }
}

impl StreamReader for Reader {
    fn feed(&mut self, event: &str, data: &str) -> Result<Vec<StreamEvent>, StreamError> {
        if data.trim() == "[DONE]" {
            return Ok(Vec::new());
        }
        let v = parse(data)?;
        let mut out = Vec::new();
        let place = &v["output_index"];
        match v["type"].as_str().unwrap_or(event) {
            "response.output_item.added" => match v["item"]["type"].as_str() {
                Some("function_call") => {
                    let field = |f: &str| v["item"][f].as_str().unwrap_or_default().to_owned();
                    let (id, name) = (field("call_id"), field("name"));
                    let index = self.add(place, json!({ "type": "tool_use", "id": id, "name": name, "input": {} }));
                    out.push(StreamEvent::ToolUseStarted { index, id, name });
                }
                Some("message") => {
                    self.add(place, text_block(""));
                }
                _ => {}
            },
            "response.output_text.delta" => {
                let text = v["delta"].as_str().unwrap_or_default();
                let block = match self.at(place) {
                    Some(item) => item.block,
                    None => self.add(place, text_block("")),
                };
                crate::wire::append(&mut self.response.content[block], "text", text);
                out.push(StreamEvent::TextDelta(text.to_owned()));
            }
            // A refusal is said in words, which are shown; the turn then counts as declined.
            "response.refusal.delta" => {
                self.response.stop_reason = Some("refusal".into());
                out.push(StreamEvent::TextDelta(v["delta"].as_str().unwrap_or_default().to_owned()));
            }
            "response.function_call_arguments.delta" => {
                if let Some(call) = self.at(place) {
                    call.raw.push_str(v["delta"].as_str().unwrap_or_default());
                    out.push(StreamEvent::ToolInputDelta { index: call.block, bytes: call.raw.len() });
                }
            }
            "response.output_item.done" => {
                let item = v["item"].clone();
                match (self.at(place).map(|call| call.block), item["type"].as_str()) {
                    (Some(block), Some(kind)) => {
                        if kind == "function_call" {
                            let raw = item["arguments"].as_str().unwrap_or_default().to_owned();
                            close_call(&mut self.response, &OpenCall { block, raw });
                        }
                        let made = std::mem::take(&mut self.response.content[block]);
                        self.response.content[block] = keep(made, Api::Responses, item);
                    }
                    // Encrypted thinking, which goes back in its place among the rest.
                    (None, Some("reasoning")) => self.response.content.push(only_kept(Api::Responses, item)),
                    _ => {}
                }
            }
            "response.completed" | "response.incomplete" => self.end(&v),
            "response.failed" => return Err(stream_error(&v["response"]["error"])),
            "error" => return Err(stream_error(if v["error"].is_object() { &v["error"] } else { &v })),
            _ => {}
        }
        Ok(out)
    }

    fn done(&self) -> bool {
        self.done
    }

    fn has_content(&self) -> bool {
        !self.response.content.is_empty()
    }

    fn finish(self: Box<Self>) -> ProviderResponse {
        self.response
    }
}
