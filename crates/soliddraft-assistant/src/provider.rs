//! Model providers. The app talks to [`Provider`] so it does not depend on one service.
//!
//! [`HttpProvider`] sends a conversation to any of the services in [`crate::service`], in the
//! format its model takes, from the desktop and from the browser alike.
//! [`MockProvider`] replays recorded or scripted streams through the same reader, so
//! tests exercise the real parsing path without a network or a key.

use crate::formats::{Api, StreamReader};
use crate::http::{self, HttpRequest, Response};
use crate::key::ApiKey;
use crate::service::{Model, ProviderKind};
use crate::sse::SseReader;
use crate::stop::Stop;
use crate::tools::{ToolSpec, schema};
use crate::wire::{ChatRequest, FALLBACK_BETA};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub use crate::wire::{ProviderResponse, StreamEvent};

/// The kind of an error answer that gave no code.
pub(crate) const NO_CODE: &str = "http_error";

/// Why a request failed.
#[derive(Clone, Debug, thiserror::Error, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderError {
    /// The API answered with an error status.
    #[error("{kind} ({status}): {message}")]
    Api {
        /// The HTTP status, or 200 for an error event inside a stream.
        status: u16,
        /// The error type, such as `rate_limit_error`.
        kind: String,
        /// The message.
        message: String,
    },
    /// The request did not reach the API, or the connection broke.
    #[error("network error: {0}")]
    Network(String),
    /// The other side did not prove who it is.
    #[error("no safe connection: {0}")]
    Untrusted(String),
    /// The request was not sent. The words say why, for the person.
    #[error("{0}")]
    Unsent(String),
    /// The stream did not follow the protocol.
    #[error("unexpected response: {0}")]
    Protocol(String),
    /// A site's server says what went wrong with its AI, in words for the person.
    #[error("{0}")]
    Told(String),
    /// The caller stopped the request.
    #[error("stopped")]
    Cancelled,
}

impl From<http::Failure> for ProviderError {
    fn from(failure: http::Failure) -> Self {
        match failure {
            http::Failure::Unreachable(why) => ProviderError::Network(why),
            http::Failure::Untrusted(why) => ProviderError::Untrusted(why),
            http::Failure::Unsent(why) => ProviderError::Unsent(why),
        }
    }
}

impl ProviderError {
    /// Whether trying again later may succeed.
    pub fn retryable(&self) -> bool {
        matches!(self, ProviderError::Network(_)) || crate::trouble::passes(self)
    }

    /// Reads an error answer. The services word these differently, and some send a page.
    pub(crate) fn read(status: u16, text: String) -> Self {
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let v = if v.is_array() { &v[0] } else { &v };
        let error = &v["error"];
        let first = |fields: &[&str]| fields.iter().find_map(|f| error[*f].as_str()).map(str::to_owned);
        let message = first(&["message"]).or_else(|| error.as_str().map(str::to_owned));
        let page = text.trim_start().starts_with('<');
        ProviderError::Api {
            status,
            kind: first(&["code", "type", "status"]).unwrap_or_else(|| NO_CODE.into()),
            message: message.unwrap_or(if page { String::new() } else { text }),
        }
    }
}

/// Where a request started with [`Provider::start`] reports.
pub struct Delivery {
    /// Sees each event as it arrives and returns `false` to stop the request.
    pub on_event: Box<dyn FnMut(StreamEvent) -> bool + Send>,
    /// Gets the result, once, at the end.
    pub on_done: Box<dyn FnOnce(Result<ProviderResponse, ProviderError>) + Send>,
    /// Ends the request at once, also while the model says nothing or the service is asked again.
    pub stop: Stop,
}

/// A model provider.
pub trait Provider: Send + Sync + 'static {
    /// A label for the interface, such as `Claude`.
    fn name(&self) -> String;

    /// The model id requests use.
    fn model(&self) -> String;

    /// What went wrong, in words for the person.
    fn explain(&self, error: &ProviderError) -> String {
        error.to_string()
    }

    /// Sends one request and streams the reply. `on_event` sees each event as it arrives
    /// and returns `false` to stop the request.
    fn send(
        &self,
        request: &ChatRequest,
        on_event: &mut dyn FnMut(StreamEvent) -> bool,
    ) -> Result<ProviderResponse, ProviderError>;

    /// Starts one request and returns at once; what happens arrives through `delivery`.
    ///
    /// The default runs [`Provider::send`] beside the interface. A WebAssembly build has no
    /// threads, so there it runs in place, and a provider that has to wait on the network
    /// overrides this to stream without blocking.
    fn start(self: Arc<Self>, request: ChatRequest, delivery: Delivery) {
        let work = move || {
            let Delivery { mut on_event, on_done, stop } = delivery;
            on_done(self.send(&request, &mut |event| !stop.stopped() && on_event(event)));
        };
        #[cfg(not(target_arch = "wasm32"))]
        http::aside(work);
        #[cfg(target_arch = "wasm32")]
        http::run(move || async move { work() });
    }
}

/// Reads one event stream to the end in a format. The flag says whether any of the reply
/// had arrived when it failed.
pub async fn read_stream(
    api: Api,
    response: &mut Response,
    on_event: &mut dyn FnMut(StreamEvent) -> bool,
) -> Result<ProviderResponse, (ProviderError, bool)> {
    let mut reading = Reading::new(api);
    loop {
        match response.chunk().await {
            Ok(Some(bytes)) => {
                if reading.push(&bytes, on_event)? {
                    return Ok(reading.finish());
                }
            }
            Ok(None) => return reading.end(on_event),
            Err(e) => return Err((e.into(), reading.reader.has_content())),
        }
    }
}

/// A stream being read.
struct Reading {
    sse: SseReader,
    reader: Box<dyn StreamReader>,
}

impl Reading {
    fn new(api: Api) -> Self {
        Self { sse: SseReader::default(), reader: api.reader() }
    }

    /// Reads more bytes. True once the reply is complete.
    fn push(
        &mut self,
        bytes: &[u8],
        on_event: &mut dyn FnMut(StreamEvent) -> bool,
    ) -> Result<bool, (ProviderError, bool)> {
        for event in self.sse.push(bytes) {
            self.event(&event, on_event)?;
            if self.reader.done() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn event(
        &mut self,
        event: &crate::sse::SseEvent,
        on_event: &mut dyn FnMut(StreamEvent) -> bool,
    ) -> Result<(), (ProviderError, bool)> {
        match self.reader.feed(&event.event, &event.data) {
            Ok(events) => {
                for e in events {
                    if !on_event(e) {
                        return Err((ProviderError::Cancelled, self.reader.has_content()));
                    }
                }
                Ok(())
            }
            Err(e) => {
                let error = ProviderError::Api { status: 200, kind: e.kind, message: e.message };
                Err((error, self.reader.has_content()))
            }
        }
    }

    fn end(mut self, on_event: &mut dyn FnMut(StreamEvent) -> bool) -> Result<ProviderResponse, (ProviderError, bool)> {
        if let Some(event) = self.sse.end() {
            match self.event(&event, on_event) {
                // The last event was cut in the middle, with the rest of the answer.
                Err((ProviderError::Api { kind, .. }, _)) if kind == "protocol_error" => {}
                read => read?,
            }
        }
        if self.reader.complete() {
            return Ok(self.finish());
        }
        Err((ProviderError::Network("the answer stopped before its end".into()), self.reader.has_content()))
    }

    fn finish(self) -> ProviderResponse {
        self.reader.finish()
    }
}

/// Reads a whole recorded stream in a format.
pub fn read_recorded(
    api: Api,
    bytes: &[u8],
    on_event: &mut dyn FnMut(StreamEvent) -> bool,
) -> Result<ProviderResponse, (ProviderError, bool)> {
    let mut reading = Reading::new(api);
    if reading.push(bytes, on_event)? { Ok(reading.finish()) } else { reading.end(on_event) }
}

/// A service with a key and a model, ready to talk.
pub struct HttpProvider {
    kind: ProviderKind,
    key: Option<ApiKey>,
    model: Model,
    address: String,
    /// Names this conversation to OpenCode, which keeps its requests together by it.
    session: String,
    retries: u32,
}

impl HttpProvider {
    /// `model` on `kind` with `key`. `address` is where [`ProviderKind::Other`] answers, or an
    /// address to use in place of the service's own.
    /// `SOLIDDRAFT_RECORD_DIR` saves every raw stream there on the desktop, for new test
    /// fixtures.
    pub fn new(kind: ProviderKind, key: Option<ApiKey>, model: Model, address: &str) -> Self {
        Self { kind, key, model, address: address.to_owned(), session: crate::key::fresh_id(), retries: 2 }
    }

    fn request(&self, chat: &ChatRequest) -> HttpRequest {
        let api = self.model.api;
        let base = self.kind.base(api, self.model.is_go(), &self.address);
        let mut body = api.body(self.kind, &self.model, chat);
        let falls_back = crate::wire::falls_back(self.kind, &self.model, &self.address);
        if falls_back {
            body["fallbacks"] = json!("default");
        }
        let mut request = HttpRequest::post(format!("{base}{}", api.path()), body.to_string());
        self.kind.sign(&mut request, self.key.as_ref());
        if falls_back {
            request.headers.push(("anthropic-beta", FALLBACK_BETA.into()));
        }
        if self.kind == ProviderKind::OpenCode {
            request.headers.push(("x-opencode-session", self.session.clone()));
            if api == Api::Messages {
                request.headers.push(("anthropic-version", "2023-06-01".into()));
            }
        }
        request
    }

    async fn open(&self, request: &HttpRequest) -> Result<Response, ProviderError> {
        let response = http::open(request).await?;
        match response.status {
            200 => Ok(response),
            status => Err(ProviderError::read(status, response.text().await.unwrap_or_default())),
        }
    }

    async fn once(
        &self,
        chat: &ChatRequest,
        on_event: &mut dyn FnMut(StreamEvent) -> bool,
    ) -> Result<ProviderResponse, (ProviderError, bool)> {
        let mut response = self.open(&self.request(chat)).await.map_err(|e| (e, false))?;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(dir) = crate::environment::var_os("SOLIDDRAFT_RECORD_DIR") {
            let mut raw = Vec::new();
            while let Some(bytes) = response.chunk().await.map_err(|e| (ProviderError::from(e), false))? {
                raw.extend(bytes);
            }
            let name = format!("{}.sse", crate::key::fresh_id());
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(std::path::Path::new(&dir).join(name), &raw);
            return read_recorded(self.model.api, &raw, on_event);
        }
        let mut answer = read_stream(self.model.api, &mut response, on_event).await?;
        if answer.model.is_empty() {
            answer.model.clone_from(&self.model.id);
        }
        Ok(answer)
    }

    async fn exchange(
        &self,
        chat: &ChatRequest,
        on_event: &mut dyn FnMut(StreamEvent) -> bool,
    ) -> Result<ProviderResponse, ProviderError> {
        let mut attempt = 0;
        loop {
            match self.once(chat, on_event).await {
                Ok(r) => return Ok(r),
                // Retry only before any content streamed, so nothing shown is repeated.
                Err((e, false)) if e.retryable() && attempt < self.retries => {
                    attempt += 1;
                    log::warn!("assistant request failed; trying again");
                    http::pause(1000 * 2u32.pow(attempt)).await;
                }
                Err((e, _)) => return Err(e),
            }
        }
    }

    /// Asks the model something small and stops as soon as it starts to answer. This finds
    /// what a list cannot: an account without credit, a model the account may not use, or one
    /// that cannot use tools, which every real request brings.
    pub(crate) async fn try_out(&self) -> Result<(), ProviderError> {
        let chat = ChatRequest {
            system: "Answer with the word OK.".into(),
            tools: vec![ToolSpec {
                name: "note".into(),
                description: "Does nothing. There is no need to use it.".into(),
                input_schema: schema::object(&[("text", schema::string("Any text"))]),
            }],
            messages: vec![crate::wire::Message::user_text(&["Are you there?"])],
            effort: crate::wire::Effort::Low,
            max_tokens: 1024,
        };
        let mut request = self.request(&chat);
        // A model on the person's own computer may have to load first.
        request.limit = Duration::from_secs(120);
        let mut response = self.open(&request).await?;
        let (mut sse, mut reader) = (SseReader::default(), self.model.api.reader());
        while let Some(bytes) = response.chunk().await? {
            if let Some(event) = sse.push(&bytes).into_iter().next() {
                return match reader.feed(&event.event, &event.data) {
                    Ok(_) => Ok(()),
                    Err(e) => Err(ProviderError::Api { status: 200, kind: e.kind, message: e.message }),
                };
            }
        }
        Err(ProviderError::Network("the answer stopped before its end".into()))
    }
}

impl Provider for HttpProvider {
    fn name(&self) -> String {
        self.kind.label().into()
    }

    fn model(&self) -> String {
        self.model.name.clone()
    }

    fn explain(&self, error: &ProviderError) -> String {
        crate::trouble::explain(self.kind, self.key.as_ref(), &self.address, error)
    }

    fn send(
        &self,
        request: &ChatRequest,
        on_event: &mut dyn FnMut(StreamEvent) -> bool,
    ) -> Result<ProviderResponse, ProviderError> {
        #[cfg(not(target_arch = "wasm32"))]
        return http::finish(self.exchange(request, on_event));
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (request, on_event);
            Err(ProviderError::Protocol("the browser cannot wait for a reply; use start".into()))
        }
    }

    fn start(self: Arc<Self>, request: ChatRequest, delivery: Delivery) {
        http::run(move || async move {
            let Delivery { mut on_event, on_done, stop } = delivery;
            let answer = stop.or(self.exchange(&request, &mut *on_event)).await;
            on_done(answer.unwrap_or(Err(ProviderError::Cancelled)));
        });
    }
}

/// One scripted reply for [`MockProvider`].
#[derive(Clone, Debug, PartialEq)]
pub enum MockTurn {
    /// A raw recorded event stream, replayed as is.
    Recorded(String),
    /// A reply built from text and tool calls; it is encoded as an event stream, split
    /// into small deltas, and read back like a real one.
    Reply {
        /// Text before the tool calls.
        text: String,
        /// Tool calls: name and input.
        tool_calls: Vec<(String, Value)>,
    },
    /// An error status from the API.
    Error {
        /// HTTP status.
        status: u16,
        /// Error type.
        kind: String,
    },
}

impl MockTurn {
    /// A text-only reply.
    pub fn text(text: &str) -> Self {
        MockTurn::Reply { text: text.into(), tool_calls: vec![] }
    }

    /// A reply with text and tool calls.
    pub fn tools(text: &str, calls: Vec<(&str, Value)>) -> Self {
        MockTurn::Reply { text: text.into(), tool_calls: calls.into_iter().map(|(n, v)| (n.to_owned(), v)).collect() }
    }

    /// Encodes the turn as a Messages API event stream.
    pub fn to_sse(&self, model: &str, seq: usize) -> String {
        let (text, calls) = match self {
            MockTurn::Recorded(s) => return s.clone(),
            MockTurn::Reply { text, tool_calls } => (text, tool_calls),
            MockTurn::Error { .. } => return String::new(),
        };
        let mut out = String::new();
        let mut ev = |name: &str, data: Value| out.push_str(&format!("event: {name}\ndata: {data}\n\n"));
        ev(
            "message_start",
            json!({"type":"message_start","message":{"id":format!("msg_mock_{seq}"),"type":"message","role":"assistant","model":model,"content":[],"stop_reason":null,"usage":{"input_tokens":12,"output_tokens":1,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
        );
        let mut index = 0;
        // Opus 5.5 always thinks; with the default display the block arrives empty.
        ev(
            "content_block_start",
            json!({"type":"content_block_start","index":index,"content_block":{"type":"thinking","thinking":""}}),
        );
        ev(
            "content_block_delta",
            json!({"type":"content_block_delta","index":index,"delta":{"type":"thinking_delta","thinking":""}}),
        );
        ev(
            "content_block_delta",
            json!({"type":"content_block_delta","index":index,"delta":{"type":"signature_delta","signature":format!("mock-signature-{seq}")}}),
        );
        ev("content_block_stop", json!({"type":"content_block_stop","index":index}));
        index += 1;
        ev("ping", json!({"type":"ping"}));
        if !text.is_empty() {
            ev(
                "content_block_start",
                json!({"type":"content_block_start","index":index,"content_block":{"type":"text","text":""}}),
            );
            for chunk in chunks(text, 7) {
                ev(
                    "content_block_delta",
                    json!({"type":"content_block_delta","index":index,"delta":{"type":"text_delta","text":chunk}}),
                );
            }
            ev("content_block_stop", json!({"type":"content_block_stop","index":index}));
            index += 1;
        }
        for (i, (name, input)) in calls.iter().enumerate() {
            ev(
                "content_block_start",
                json!({"type":"content_block_start","index":index,"content_block":{"type":"tool_use","id":format!("toolu_mock_{seq}_{i}"),"name":name,"input":{}}}),
            );
            for chunk in chunks(&input.to_string(), 16) {
                ev(
                    "content_block_delta",
                    json!({"type":"content_block_delta","index":index,"delta":{"type":"input_json_delta","partial_json":chunk}}),
                );
            }
            ev("content_block_stop", json!({"type":"content_block_stop","index":index}));
            index += 1;
        }
        let stop = if calls.is_empty() { "end_turn" } else { "tool_use" };
        ev(
            "message_delta",
            json!({"type":"message_delta","delta":{"stop_reason":stop,"stop_sequence":null},"usage":{"output_tokens":40}}),
        );
        ev("message_stop", json!({"type":"message_stop"}));
        out
    }
}

fn chunks(s: &str, n: usize) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    chars.chunks(n).map(|c| c.iter().collect()).collect()
}

/// A provider that plays back scripted turns in order and records every request.
pub struct MockProvider {
    model: String,
    turns: Mutex<std::collections::VecDeque<MockTurn>>,
    requests: Mutex<Vec<ChatRequest>>,
    seq: Mutex<usize>,
}

impl MockProvider {
    /// A provider that answers with `turns`, one per request.
    pub fn new(turns: Vec<MockTurn>) -> Self {
        Self {
            model: crate::DEFAULT_MODEL.into(),
            turns: Mutex::new(turns.into()),
            requests: Mutex::new(Vec::new()),
            seq: Mutex::new(0),
        }
    }

    /// Adds turns to the end of the script.
    pub fn push(&self, turns: impl IntoIterator<Item = MockTurn>) {
        self.turns.lock().unwrap().extend(turns);
    }

    /// Every request received so far.
    pub fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }

    /// How many scripted turns are left.
    pub fn remaining(&self) -> usize {
        self.turns.lock().unwrap().len()
    }
}

impl Provider for MockProvider {
    fn name(&self) -> String {
        "Mock".into()
    }

    fn model(&self) -> String {
        self.model.clone()
    }

    fn send(
        &self,
        request: &ChatRequest,
        on_event: &mut dyn FnMut(StreamEvent) -> bool,
    ) -> Result<ProviderResponse, ProviderError> {
        self.requests.lock().unwrap().push(request.clone());
        let seq = {
            let mut s = self.seq.lock().unwrap();
            *s += 1;
            *s
        };
        let turn = self
            .turns
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| ProviderError::Protocol("the mock provider has no turn left".into()))?;
        if let MockTurn::Error { status, kind } = &turn {
            return Err(ProviderError::Api { status: *status, kind: kind.clone(), message: "mock error".into() });
        }
        let sse = turn.to_sse(&self.model, seq);
        read_recorded(Api::Messages, sse.as_bytes(), on_event).map_err(|(e, _)| e)
    }
}
