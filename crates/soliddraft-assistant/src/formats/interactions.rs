//! Gemini's Interactions, which Google recommends for new work. Nothing is stored on the
//! service: each request carries every step so far, the model's own exactly as they came.

use super::{
    Api, NO_PICTURE, OpenCall, StreamReader, close_call, keep, kept, only_kept, parse, result_parts, stream_error,
};
use crate::service::Model;
use crate::wire::{ChatRequest, ProviderResponse, Role, StreamError, StreamEvent, block_type, text_block};
use serde_json::{Value, json};

pub(super) fn body(model: &Model, request: &ChatRequest) -> Value {
    let mut input: Vec<Value> = Vec::new();
    // A result names the tool it came from, which the conversation keeps only with the call.
    let mut names: Vec<(&Value, &Value)> = Vec::new();
    for message in &request.messages {
        for block in &message.content {
            if block_type(block) == "tool_use" {
                names.push((&block["id"], &block["name"]));
            }
            if let Some(step) = kept(block, Api::Interactions) {
                input.push(step.clone());
                continue;
            }
            match (block_type(block), message.role) {
                ("text", role) => {
                    let kind = if role == Role::User { "user_input" } else { "model_output" };
                    input.push(json!({ "type": kind, "content": [{ "type": "text", "text": block["text"] }] }));
                }
                ("tool_use", _) => input.push(json!({
                    "type": "function_call",
                    "id": block["id"],
                    "name": block["name"],
                    "arguments": block["input"],
                })),
                ("tool_result", _) => {
                    let (text, picture) = result_parts(block);
                    let mut result = vec![json!({ "type": "text", "text": text })];
                    result.extend(picture.map(|png| match model.images {
                        true => json!({ "type": "image", "mime_type": "image/png", "data": png }),
                        false => json!({ "type": "text", "text": NO_PICTURE }),
                    }));
                    let id = &block["tool_use_id"];
                    let name = names.iter().rfind(|(i, _)| *i == id).map(|(_, n)| (*n).clone());
                    input.push(json!({ "type": "function_result", "name": name, "call_id": id, "result": result }));
                }
                _ => {}
            }
        }
    }
    let tools: Vec<Value> = request
        .tools
        .iter()
        .map(|t| json!({ "type": "function", "name": t.name, "description": t.description, "parameters": t.input_schema }))
        .collect();
    let mut body = json!({
        "model": model.sent_id(),
        "system_instruction": request.system,
        "input": input,
        "generation_config": { "max_output_tokens": super::output_limit(model, request) },
        "store": false,
        "stream": true,
    });
    if !tools.is_empty() {
        body["tools"] = json!(tools);
    }
    body
}

/// A step as it arrives.
struct Step {
    place: u64,
    /// The step itself, put together from its pieces.
    item: Value,
    /// The words or the call it becomes; thinking becomes neither.
    call: Option<OpenCall>,
}

#[derive(Default)]
pub(super) struct Reader {
    response: ProviderResponse,
    steps: Vec<Step>,
    done: bool,
}

impl Reader {
    fn end_step(&mut self, place: u64) {
        let Some(at) = self.steps.iter().position(|s| s.place == place) else { return };
        let Step { mut item, call, .. } = self.steps.remove(at);
        match call {
            Some(call) => {
                let made = std::mem::take(&mut self.response.content[call.block]);
                if block_type(&made) == "tool_use" {
                    self.response.content[call.block] = made;
                    if !call.raw.is_empty() {
                        close_call(&mut self.response, &call);
                    }
                    item["arguments"] = self.response.content[call.block]["input"].clone();
                } else {
                    item["content"] = json!([{ "type": "text", "text": made["text"] }]);
                    self.response.content[call.block] = made;
                }
                let made = std::mem::take(&mut self.response.content[call.block]);
                self.response.content[call.block] = keep(made, Api::Interactions, item);
            }
            None => self.response.content.push(only_kept(Api::Interactions, item)),
        }
    }
}

impl StreamReader for Reader {
    fn feed(&mut self, event: &str, data: &str) -> Result<Vec<StreamEvent>, StreamError> {
        if data.trim() == "[DONE]" {
            return Ok(Vec::new());
        }
        let v = parse(data)?;
        let mut out = Vec::new();
        let place = v["index"].as_u64().unwrap_or_default();
        match v["event_type"].as_str().unwrap_or(event) {
            "interaction.created" => {
                self.response.id = v["interaction"]["id"].as_str().unwrap_or_default().to_owned();
                self.response.model = v["interaction"]["model"].as_str().unwrap_or_default().to_owned();
            }
            "step.start" => {
                let item = v["step"].clone();
                let block = self.response.content.len();
                let call = match item["type"].as_str() {
                    Some("function_call") => {
                        let field = |f: &str| item[f].as_str().unwrap_or_default().to_owned();
                        let (id, name) = (field("id"), field("name"));
                        let input = if item["arguments"].is_object() { item["arguments"].clone() } else { json!({}) };
                        self.response
                            .content
                            .push(json!({ "type": "tool_use", "id": id, "name": name, "input": input }));
                        out.push(StreamEvent::ToolUseStarted { index: block, id, name });
                        Some(OpenCall { block, raw: String::new() })
                    }
                    Some("model_output") => {
                        let text: String = item["content"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|p| p["text"].as_str())
                            .collect();
                        self.response.content.push(text_block(&text));
                        if !text.is_empty() {
                            out.push(StreamEvent::TextDelta(text));
                        }
                        Some(OpenCall { block, raw: String::new() })
                    }
                    _ => None,
                };
                self.steps.push(Step { place, item, call });
            }
            "step.delta" => {
                let Some(step) = self.steps.iter_mut().find(|s| s.place == place) else { return Ok(out) };
                let delta = &v["delta"];
                match (delta["type"].as_str(), &mut step.call) {
                    (Some("text"), Some(call)) => {
                        let text = delta["text"].as_str().unwrap_or_default();
                        crate::wire::append(&mut self.response.content[call.block], "text", text);
                        out.push(StreamEvent::TextDelta(text.to_owned()));
                    }
                    (Some("arguments_delta"), Some(call)) => {
                        call.raw.push_str(delta["arguments"].as_str().unwrap_or_default());
                        out.push(StreamEvent::ToolInputDelta { index: call.block, bytes: call.raw.len() });
                    }
                    (Some("thought_signature"), _) => step.item["signature"] = delta["signature"].clone(),
                    (Some("thought_summary"), _) => match step.item["summary"].as_array_mut() {
                        Some(parts) => parts.push(delta["content"].clone()),
                        None => step.item["summary"] = json!([delta["content"]]),
                    },
                    _ => {}
                }
            }
            "step.stop" => self.end_step(place),
            "interaction.completed" => {
                let interaction = &v["interaction"];
                let count = |f: &str| interaction["usage"][f].as_u64().unwrap_or_default();
                let cached = count("total_cached_tokens");
                self.response.usage.cache_read_input_tokens = cached;
                self.response.usage.input_tokens = count("total_input_tokens").saturating_sub(cached);
                self.response.usage.output_tokens = count("total_output_tokens") + count("total_thought_tokens");
                let calls = self.response.content.iter().any(|b| block_type(b) == "tool_use");
                let stop = match interaction["status"].as_str() {
                    Some("failed" | "cancelled") => return Err(stream_error(&interaction["error"])),
                    Some("incomplete") => "max_tokens",
                    _ if calls => "tool_use",
                    _ => "end_turn",
                };
                self.response.stop_reason = Some(stop.into());
                self.done = true;
            }
            "error" => {
                let error = stream_error(&v["error"]);
                // Google's words for an answer its safety rules held back.
                if matches!(error.kind.as_str(), "safety" | "prohibited_content" | "blocklist" | "recitation") {
                    self.response.stop_reason = Some("refusal".into());
                    self.done = true;
                } else {
                    return Err(error);
                }
            }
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
