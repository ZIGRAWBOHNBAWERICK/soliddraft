//! Every service's format against a stand-in for the service: what the app sends, and what it
//! makes of the reply. The replies are the streams each service documents, cut anywhere.

use serde_json::{Value, json};
use soliddraft_assistant::connect::Why;
use soliddraft_assistant::formats::Api;
use soliddraft_assistant::provider::read_recorded;
use soliddraft_assistant::tools::schema::{integer, object};
use soliddraft_assistant::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A request as it arrived: its first line and headers, lower-cased, and its body.
type Seen = Arc<Mutex<Vec<(String, Value)>>>;

/// Answers each request with what `reply` says: a status and a body.
fn stand_in(reply: impl Fn(&str, &Value) -> (u16, String) + Send + 'static) -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Seen::default();
    let kept = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream: TcpStream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
                    break;
                }
                head.push_str(&line.to_ascii_lowercase());
            }
            let length =
                head.lines().find_map(|l| l.strip_prefix("content-length:")).map_or(0, |v| v.trim().parse().unwrap());
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            let (status, text) = reply(&head, &body);
            kept.lock().unwrap().push((head, body));
            // Small pieces, so events arrive cut in two.
            let _ =
                write!(stream, "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", text.len());
            for piece in text.as_bytes().chunks(37) {
                let _ = stream.write_all(piece);
            }
        }
    });
    (url, seen)
}

/// The stand-in's address is shared by the whole process.
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn recorded(name: &str) -> String {
    std::fs::read_to_string(format!("{}/tests/streams/{name}.sse", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

struct Counter(Vec<Value>);

impl ToolHost for Counter {
    fn tools(&self) -> Vec<ToolSpec> {
        let input_schema = object(&[("n", integer("how many"))]);
        vec![ToolSpec { name: "add".into(), description: "Adds".into(), input_schema }]
    }

    fn call(&mut self, _: &str, input: Value, _: &Caller) -> ToolOutput {
        self.0.push(input.clone());
        ToolOutput { image: Some("UE5H".into()), ..ToolOutput::json(&json!({ "total": input["n"] })) }
    }
}

/// One turn with a tool call, on every format: the same words, the same call with the same
/// input, and the second request carries the first reply back the way the service wants it.
#[test]
fn a_tool_turn_is_the_same_on_every_service() {
    let _alone = alone();
    let cases = [
        (ProviderKind::Anthropic, "claude-opus-5-6", "messages"),
        (ProviderKind::OpenRouter, "openai/gpt-6.3-astra", "messages"),
        (ProviderKind::OpenAi, "gpt-6.3-astra", "responses"),
        (ProviderKind::Gemini, "gemini-helium", "interactions"),
        (ProviderKind::OpenCode, "opencode-go/kimi-k3", "chat"),
        (ProviderKind::Other, "llama", "chat-local"),
    ];
    for (kind, id, stream) in cases {
        let (tool, done) = (recorded(&format!("{stream}-tool")), recorded(&format!("{stream}-done")));
        let (url, seen) = stand_in(move |_, body| {
            let answered = body.to_string().contains("total");
            (200, if answered { done.clone() } else { tool.clone() })
        });
        service::send_to(Some(url));
        let key = ApiKey::new("sk-test-0123456789");
        let model = Model { images: kind != ProviderKind::Other, ..Model::known(kind, id) };
        let provider = Arc::new(HttpProvider::new(kind, key, model, ""));
        let mut host = Counter(Vec::new());
        let mut talk = Conversation::new(provider, host.tools(), ConversationConfig::new("You count."));
        talk.send("add two", Some("<model_summary/>")).unwrap();
        let events = talk.wait(&mut host);
        service::send_to(None);
        assert!(matches!(events.last(), Some(ChatEvent::Finished { .. })), "{kind}: {events:?}");
        let said: String =
            events.iter().filter_map(|e| if let ChatEvent::Text(t) = e { Some(t.as_str()) } else { None }).collect();
        assert_eq!(said, "Adding two.Done: 2.", "{kind}");
        assert_eq!(host.0, [json!({ "n": 2 })], "{kind}");

        let seen = seen.lock().unwrap();
        let [(head, first), (_, second)] = &seen[..] else { panic!("{kind}: {} requests", seen.len()) };
        assert!(head.starts_with(&format!("post /{}/", kind.id())), "{head}");
        let by = match kind {
            ProviderKind::Anthropic => "x-api-key: sk-test",
            ProviderKind::Gemini => "x-goog-api-key: sk-test",
            _ => "authorization: bearer sk-test",
        };
        assert!(head.contains(by) && head.contains("user-agent: soliddraft/"), "{head}");
        assert_eq!(head.contains("x-opencode-session: "), kind == ProviderKind::OpenCode);
        assert_eq!(first["stream"], true);
        let first = first.to_string();
        assert!(first.contains("You count.") && first.contains("add two") && !first.contains("sk-test"), "{first}");
        match stream {
            "messages" => {
                let echoed = &second["messages"][1]["content"];
                assert_eq!(echoed[0], json!({"type": "thinking", "thinking": "", "signature": "sig-1"}));
                assert_eq!(second["messages"][2]["content"][0]["tool_use_id"], "call_1");
                // Only Claude takes the settings only Claude has.
                assert_eq!(second["tools"][0].get("strict").is_some(), kind == ProviderKind::Anthropic);
            }
            "responses" => {
                let items: Vec<&Value> = second["input"].as_array().unwrap().iter().collect();
                assert_eq!(items[2]["encrypted_content"], "sealed-1", "the thinking goes back as it came");
                assert_eq!((&items[3]["id"], &items[4]["id"]), (&json!("msg_1"), &json!("fc_1")));
                assert_eq!(
                    (&items[5]["type"], &items[5]["call_id"]),
                    (&json!("function_call_output"), &json!("call_1"))
                );
                assert_eq!(items[5]["output"][1]["image_url"], "data:image/png;base64,UE5H");
                assert_eq!((&second["store"], &second["reasoning"]["effort"]), (&json!(false), &json!("medium")));
            }
            "interactions" => {
                let steps = second["input"].as_array().unwrap();
                let kinds: Vec<&str> = steps.iter().map(|s| s["type"].as_str().unwrap()).collect();
                assert_eq!(
                    kinds,
                    ["user_input", "user_input", "thought", "model_output", "function_call", "function_result"]
                );
                assert_eq!(steps[2]["signature"], "sig-1");
                assert_eq!((&steps[4]["arguments"], &steps[5]["name"]), (&json!({"n": 2}), &json!("add")));
            }
            _ => {
                let messages = second["messages"].as_array().unwrap();
                let roles: Vec<&str> = messages.iter().map(|m| m["role"].as_str().unwrap()).collect();
                let thinks = kind == ProviderKind::OpenCode;
                let expected = ["system", "user", "assistant", "tool", "user"];
                assert_eq!(roles, expected[..if thinks { 5 } else { 4 }], "a model that sees gets the picture");
                assert_eq!(messages[2]["tool_calls"][0]["function"]["arguments"], r#"{"n":2}"#);
                assert_eq!(messages[2].get("reasoning_content"), thinks.then(|| json!("Two.")).as_ref());
                assert_eq!(messages[3]["tool_call_id"], messages[2]["tool_calls"][0]["id"]);
            }
        }
    }
}

/// Stopping, a reply cut short, a refusal and an error inside the stream end the same way.
#[test]
fn every_format_stops_refuses_and_fails_alike() {
    let read = |api, text: &str| read_recorded(api, text.as_bytes(), &mut |_| true);
    let chunk = |v: Value| format!("data: {v}\n\n");
    for (api, stream) in [
        (Api::Messages, "messages"),
        (Api::Responses, "responses"),
        (Api::Chat, "chat"),
        (Api::Interactions, "interactions"),
    ] {
        let whole = recorded(&format!("{stream}-tool"));
        let stopped = read_recorded(api, whole.as_bytes(), &mut |_| false).unwrap_err();
        assert!(matches!(stopped.0, ProviderError::Cancelled), "{stream}");
        let cut = read(api, &whole[..whole.len() / 2]).unwrap_err();
        assert!(matches!(cut.0, ProviderError::Network(_)), "{stream}: {cut:?}");
    }
    let ends = |r: Result<ProviderResponse, _>| {
        r.map_err(|(e, _): (ProviderError, bool)| e.to_string()).unwrap().stop_reason.unwrap()
    };
    let full =
        json!({"type": "response.incomplete", "response": {"incomplete_details": {"reason": "max_output_tokens"}}});
    assert_eq!(ends(read(Api::Responses, &chunk(full))), "max_tokens");
    let full = json!({"choices": [{"delta": {"content": "x"}, "finish_reason": "length"}]});
    assert_eq!(ends(read(Api::Chat, &chunk(full))), "max_tokens");
    let full = json!({"event_type": "interaction.completed", "interaction": {"status": "incomplete"}});
    assert_eq!(ends(read(Api::Interactions, &chunk(full))), "max_tokens");
    let no = json!({"type": "response.refusal.delta", "delta": "No."});
    let end = json!({"type": "response.completed", "response": {}});
    assert_eq!(ends(read(Api::Responses, &(chunk(no) + &chunk(end)))), "refusal");
    let no = json!({"choices": [{"delta": {}, "finish_reason": "content_filter"}]});
    assert_eq!(ends(read(Api::Chat, &chunk(no))), "refusal");
    let no = json!({"event_type": "error", "error": {"code": "safety", "message": "x"}});
    assert_eq!(ends(read(Api::Interactions, &chunk(no))), "refusal");
    for (api, error) in [
        (Api::Responses, json!({"type": "error", "code": "rate_limit_exceeded", "message": "slow down"})),
        (
            Api::Responses,
            json!({"type": "response.failed", "response": {"error": {"code": "server_error", "message": "slow down"}}}),
        ),
        (Api::Chat, json!({"error": {"code": 502, "message": "slow down"}})),
        (
            Api::Interactions,
            json!({"event_type": "error", "error": {"code": "gateway_timeout", "message": "slow down"}}),
        ),
    ] {
        let failed = read(api, &chunk(error)).unwrap_err().0;
        assert!(failed.to_string().contains("slow down"), "{failed}");
    }
    // A tool call that is not JSON goes back to the model as it was written.
    let bad = json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c", "function": {"name": "add", "arguments": "{\"n\": tw"}}]}, "finish_reason": "tool_calls"}]});
    assert_eq!(read(Api::Chat, &chunk(bad)).unwrap().invalid_inputs, [(0, "{\"n\": tw".to_owned())]);
}

/// Changing the service in the middle of a conversation keeps what was said and done.
#[test]
fn a_conversation_goes_on_with_another_service() {
    let _alone = alone();
    let (url, seen) = stand_in(|head, body| {
        let stream = if head.contains("/gemini/") { "interactions" } else { "responses" };
        (200, recorded(&format!("{stream}-{}", if body.to_string().contains("total") { "done" } else { "tool" })))
    });
    service::send_to(Some(url));
    let on = |kind: ProviderKind| Arc::new(HttpProvider::new(kind, ApiKey::new("k"), kind.default_model(), ""));
    let mut host = Counter(Vec::new());
    let mut talk = Conversation::new(on(ProviderKind::OpenAi), host.tools(), ConversationConfig::new("You count."));
    talk.send("add two", None).unwrap();
    talk.wait(&mut host);
    let mut next = Conversation::new(on(ProviderKind::Gemini), host.tools(), ConversationConfig::new("You count."));
    next.go_on_from(talk);
    let mut talk = next;
    talk.send("and again?", None).unwrap();
    let events = talk.wait(&mut host);
    service::send_to(None);
    assert!(matches!(events.last(), Some(ChatEvent::Finished { .. })), "{events:?}");
    let (_, last) = seen.lock().unwrap().last().unwrap().clone();
    let kinds: Vec<&str> = last["input"].as_array().unwrap().iter().map(|s| s["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["user_input", "model_output", "function_call", "function_result", "model_output", "user_input"]);
    assert!(!last.to_string().contains("sealed"), "another service's sealed thinking stays behind");
}

/// Pasting a key: a good one, a wrong one, one without credit and one without the Go plan.
#[test]
fn connecting_says_what_a_key_opens_or_what_is_wrong() {
    let _alone = alone();
    let ask =
        |kind, key: &str, wanted| http::finish(connect::connect(kind, ApiKey::new(key), "", wanted, Why::Connect));
    let models = |ids: &[&str]| {
        json!({ "data": ids.iter().map(|id| json!({"id": id, "created": 1})).collect::<Vec<_>>() }).to_string()
    };
    let (url, seen) = stand_in(move |head, _| {
        let list = json!({"data": [{"id": "kimi-k3", "name": "Kimi K3", "type": "chat", "created": 1,
            "capabilities": {"tools": {"supported": true}}, "api": {"chat-completions": {}}, "cost": {"text": {"input": {"price": 1.0}}}}]});
        match head {
            _ if head.contains("bearer wrong") => (401, r#"{"error":{"code":"invalid_api_key","message":"Incorrect API key provided: wrong"}}"#.into()),
            _ if head.contains("/opencode/usage") && !head.contains("bearer go") => (403, r#"{"type":"error","error":{"type":"EntitlementError","message":"OpenCode Go subscription required."}}"#.into()),
            _ if head.contains("/opencode/") && head.starts_with("get") => (200, list.to_string()),
            _ if head.starts_with("get") => (200, models(&["gpt-6.3-astra", "gpt-6-luna"])),
            _ if head.contains("bearer poor") => (429, r#"{"error":{"code":"credit_balance_exhausted","type":"insufficient_quota","message":"x"}}"#.into()),
            _ if head.contains("/opencode/") => (200, recorded("chat-done")),
            _ => (200, recorded("responses-done")),
        }
    });
    service::send_to(Some(url));
    let good = ask(ProviderKind::OpenAi, "good", None).unwrap();
    assert_eq!((good.model.unwrap().id.as_str(), good.trouble, good.models.len()), ("gpt-6.3-astra", None, 2));
    let before = seen.lock().unwrap().len();
    http::finish(connect::connect(ProviderKind::OpenAi, ApiKey::new("good"), "", None, Why::Look)).unwrap();
    let looked = seen.lock().unwrap()[before..].iter().all(|(head, _)| head.starts_with("get"));
    assert!(looked, "opening the page costs nothing");
    let kept = ask(ProviderKind::OpenAi, "good", Some(Model::known(ProviderKind::OpenAi, "gpt-6-luna"))).unwrap();
    assert_eq!(kept.model.unwrap().id, "gpt-6-luna", "a model chosen before stays chosen");
    let wrong = ask(ProviderKind::OpenAi, "wrong", None).unwrap_err();
    assert!(wrong.contains("doesn't know this key") && !wrong.contains("wrong"), "{wrong}");
    let poor = ask(ProviderKind::OpenAi, "poor", None).unwrap();
    assert!(poor.trouble.unwrap().contains("no credit") && poor.model.is_some());
    let go = ask(ProviderKind::OpenCode, "go", None).unwrap();
    assert_eq!(go.models.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Kimi K3 · Go", "Kimi K3 · Zen"]);
    let zen = ask(ProviderKind::OpenCode, "zen", None).unwrap();
    assert_eq!(zen.models.len(), 1);
    service::send_to(None);
    // The test asks for little, and never tells the service what the person is making. One tool
    // goes along, as in every real request.
    let asked: Vec<Value> = seen.lock().unwrap().iter().map(|(_, b)| b.clone()).filter(|b| !b.is_null()).collect();
    assert!(asked.iter().all(|b| b["tools"].as_array().is_some_and(|t| t.len() == 1)), "{asked:?}");
    let nothing =
        http::finish(connect::connect(ProviderKind::Other, None, "http://127.0.0.1:9/v1", None, Why::Connect))
            .unwrap_err();
    assert!(nothing.contains("Nothing answers at http://127.0.0.1:9/v1"), "{nothing}");
    assert!(
        connect::at_a_glance(ProviderKind::OpenAi, "sk-ant-api03-x").unwrap().contains("Paste it on the Claude card")
    );
    assert!(connect::at_a_glance(ProviderKind::Anthropic, "sk-ant-oat01-x").unwrap().contains("API key instead"));
    assert_eq!(connect::at_a_glance(ProviderKind::Anthropic, "sk-ant-api03-x"), None);
}

/// A key goes only where nobody on the way can read it.
#[test]
fn a_key_does_not_cross_the_internet_unencrypted() {
    let address = "http://llm.example.com/v1";
    let said =
        http::finish(connect::connect(ProviderKind::Other, ApiKey::new("k"), address, None, Why::Connect)).unwrap_err();
    assert!(said.contains("https://"), "{said}");
    // Settings written by hand get no further.
    let mut request = http::HttpRequest::get(format!("{address}/models"));
    request.key = ApiKey::new("k").map(|key| ("authorization", "Bearer ", key));
    assert!(matches!(http::finish(http::open(&request)), Err(http::Failure::Unsent(why)) if why == said));
}

/// An address is taken as people type it, and one where something else answers is named.
#[test]
fn an_address_is_found_or_named_as_wrong() {
    let _alone = alone();
    let ask = |address: &str, wanted| {
        http::finish(connect::connect(ProviderKind::Other, None, address, wanted, Why::Connect))
    };
    let missing = || (404, "404 page not found".to_owned());
    let (url, _) = stand_in(move |head, _| match head {
        _ if head.starts_with("get /v1/models ") => (200, json!({"data": [{"id": "qwen"}]}).to_string()),
        _ if head.starts_with("post /v1/chat/completions ") => (200, recorded("chat-local-done")),
        _ => missing(),
    });
    let found = ask(&url, None).unwrap();
    assert_eq!((found.address, found.trouble), (format!("{url}/v1"), None));
    assert_eq!(found.model.unwrap().id, "qwen");

    let (url, _) = stand_in(move |_, _| missing());
    let said = ask(&format!("{url}/v1"), None).unwrap_err();
    assert!(said.contains("isn't an AI service"), "{said}");
    let (url, _) = stand_in(|_, _| (200, "<html>welcome</html>".into()));
    assert!(ask(&url, None).unwrap_err().contains("isn't an AI service"));

    // A service without a list is known by the path that answers, and asks for a name.
    let (url, _) = stand_in(move |head, body| match head {
        _ if !head.starts_with("post /api/chat/completions ") => missing(),
        _ if body["model"] == "llama" => (200, recorded("chat-local-done")),
        _ => (400, json!({"error": {"message": "model is required"}}).to_string()),
    });
    let address = format!("{url}/api");
    let found = ask(&address, None).unwrap();
    assert_eq!(found.address, address);
    assert!(found.trouble.unwrap().contains("Type the name"));
    let named = ask(&address, Some(Model::known(ProviderKind::Other, "llama"))).unwrap();
    assert_eq!((named.model.unwrap().id.as_str(), named.trouble), ("llama", None));
}

#[test]
fn a_model_that_cannot_use_tools_is_named_when_it_connects() {
    let _alone = alone();
    let (url, _) = stand_in(|head, body| match head {
        _ if head.starts_with("get") => (200, json!({"data": [{"id": "gemma:2b"}]}).to_string()),
        _ if body.get("tools").is_some() => {
            let said = "registry.ollama.ai/library/gemma:2b does not support tools";
            (400, json!({"error": {"message": said, "type": "invalid_request_error"}}).to_string())
        }
        _ => (200, recorded("chat-local-done")),
    });
    let found = http::finish(connect::connect(ProviderKind::Other, None, &url, None, Why::Connect)).unwrap();
    assert!(found.trouble.unwrap().contains("can't use tools"));
}

/// A picture goes only to a model that sees, whatever its format.
#[test]
fn a_picture_becomes_words_for_a_model_that_cannot_see() {
    let result = json!({"type": "tool_result", "tool_use_id": "a", "content": [
        {"type": "text", "text": "drawn"},
        {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "UE5H"}},
    ]});
    let call = json!({"type": "tool_use", "id": "a", "name": "draw", "input": {}});
    let chat = wire::ChatRequest {
        system: "s".into(),
        tools: Vec::new(),
        messages: vec![
            Message::user_text(&["draw it"]),
            Message { role: Role::Assistant, content: vec![call] },
            Message { role: Role::User, content: vec![result] },
        ],
        effort: wire::Effort::Medium,
        max_tokens: 1000,
    };
    for (kind, api) in [
        (ProviderKind::OpenRouter, Api::Messages),
        (ProviderKind::OpenAi, Api::Responses),
        (ProviderKind::Gemini, Api::Interactions),
        (ProviderKind::OpenCode, Api::Chat),
    ] {
        for images in [true, false] {
            let model = Model { images, api, ..Model::known(kind, "some/model") };
            let body = api.body(kind, &model, &chat).to_string();
            assert!(body.contains("drawn"), "{body}");
            assert_eq!(body.contains("UE5H"), images, "{kind}: {body}");
            assert_eq!(body.contains("cannot be shown"), !images, "{kind}: {body}");
        }
    }
}

/// Every service has its own rule for a call's id, and Claude refuses words that are only
/// space. A conversation that began elsewhere keeps to the strictest of them.
#[test]
fn a_call_made_elsewhere_gets_an_id_every_service_takes() {
    let _alone = alone();
    let (url, seen) = stand_in(|head, body| {
        let answered = if body.to_string().contains("total") { "done" } else { "tool" };
        (200, recorded(&format!("{}-{answered}", if head.contains("/opencode/") { "chat" } else { "messages" })))
    });
    service::send_to(Some(url));
    let on = |kind: ProviderKind| Arc::new(HttpProvider::new(kind, ApiKey::new("k"), kind.default_model(), ""));
    let mut host = Counter(Vec::new());
    let mut talk = Conversation::new(on(ProviderKind::OpenCode), host.tools(), ConversationConfig::new("You count."));
    talk.send("add two", None).unwrap();
    talk.wait(&mut host);
    let first = talk.history()[1].content.iter().find_map(|b| b["id"].as_str()).unwrap().to_owned();
    assert!(first.contains(':'), "the service gave an id that Claude refuses: {first}");
    let mut next = Conversation::new(on(ProviderKind::Anthropic), host.tools(), ConversationConfig::new("You count."));
    next.go_on_from(talk);
    next.send("and again?", None).unwrap();
    next.wait(&mut host);
    service::send_to(None);
    let (_, last) = seen.lock().unwrap().last().unwrap().clone();
    let blocks = |kind: &str, field: &str| -> Vec<String> {
        let messages = last["messages"].as_array().unwrap().iter();
        let blocks = messages.flat_map(|m| m["content"].as_array().unwrap()).filter(|b| b["type"] == kind);
        blocks.map(|b| b[field].as_str().unwrap().to_owned()).collect()
    };
    let calls = blocks("tool_use", "id");
    assert_eq!((calls.len(), &calls), (1, &blocks("tool_result", "tool_use_id")));
    assert!(calls[0].chars().all(|c| c.is_ascii_alphanumeric()), "{calls:?}");

    // The same id in every reply, two of them in one, and words that are only space.
    let call = |id: &str| json!({"type": "tool_use", "id": id, "name": "add", "input": {}});
    let result = |id: &str, said: &str| json!({"type": "tool_result", "tool_use_id": id, "content": said});
    let mut history = vec![
        Message::user_text(&["go"]),
        Message { role: Role::Assistant, content: vec![wire::text_block("\n\n"), call("call_0"), call("call_0")] },
        Message { role: Role::User, content: vec![result("call_0", "first"), result("call_0", "second")] },
        Message { role: Role::Assistant, content: vec![call("call_0")] },
        Message { role: Role::User, content: vec![result("call_0", "third")] },
        Message { role: Role::Assistant, content: vec![wire::text_block(" ")] },
    ];
    soliddraft_assistant::formats::for_another_model(&mut history);
    let ids = |at: usize, field: &str| -> Vec<Value> { history[at].content.iter().map(|b| b[field].clone()).collect() };
    assert_eq!((history.len(), history[1].content.len()), (5, 2), "the empty words are gone");
    assert_eq!(ids(1, "id"), ids(2, "tool_use_id"));
    assert_eq!(ids(3, "id"), ids(4, "tool_use_id"));
    let mut all: Vec<String> = [ids(1, "id"), ids(3, "id")].concat().iter().map(Value::to_string).collect();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), 3, "no two calls share an id");
}

/// A program that gives its calls no id gets a new one for each, reply after reply.
#[test]
fn calls_without_an_id_never_share_one() {
    let call = json!({"choices": [{"delta": {"tool_calls": [{"function": {"name": "add", "arguments": "{}"}}]}, "finish_reason": "tool_calls"}]});
    let id = || {
        let read = read_recorded(Api::Chat, format!("data: {call}\n\n").as_bytes(), &mut |_| true).unwrap();
        read.content[0]["id"].as_str().unwrap().to_owned()
    };
    assert_ne!(id(), id());
}

/// A reply that was only thinking said nothing, so it is not sent back as an empty one.
#[test]
fn a_reply_of_only_thinking_is_not_sent_back_empty() {
    let _alone = alone();
    let thought = json!({"choices": [{"delta": {"reasoning_content": "Hm."}, "finish_reason": "stop"}]});
    let (url, seen) = stand_in(move |_, body| {
        let again = body.to_string().contains("well?");
        (200, if again { recorded("chat-done") } else { format!("data: {thought}\n\ndata: [DONE]\n\n") })
    });
    service::send_to(Some(url));
    let kind = ProviderKind::OpenCode;
    let provider = Arc::new(HttpProvider::new(kind, ApiKey::new("k"), kind.default_model(), ""));
    let mut host = Counter(Vec::new());
    let mut talk = Conversation::new(provider, host.tools(), ConversationConfig::new("You count."));
    talk.send("add two", None).unwrap();
    talk.wait(&mut host);
    talk.send("well?", None).unwrap();
    talk.wait(&mut host);
    service::send_to(None);
    let (_, last) = seen.lock().unwrap().last().unwrap().clone();
    let messages = last["messages"].as_array().unwrap();
    let roles: Vec<&str> = messages.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["system", "user"], "the two sides still take turns");
    assert_eq!(messages[1]["content"], "add two\n\nwell?");
}

/// Stopping ends the request itself: while the model thinks and nothing arrives, and while the
/// app waits to ask again.
#[test]
fn stopping_ends_the_request_wherever_it_is() {
    let _alone = alone();
    let within = |what: &str, done: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < end, "never: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    // Says it has begun, then thinks without a word until the app hangs up.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (began, ended) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (begins, ends) = (began.clone(), ended.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut bytes = [0; 4096];
            let _ = stream.read(&mut bytes);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n: thinking\n\n");
            begins.fetch_add(1, Ordering::SeqCst);
            while stream.read(&mut bytes).is_ok_and(|n| n > 0) {}
            ends.fetch_add(1, Ordering::SeqCst);
        }
    });
    service::send_to(Some(url));
    let start = |kind: ProviderKind| {
        let provider = Arc::new(HttpProvider::new(kind, ApiKey::new("k"), kind.default_model(), ""));
        let mut talk = Conversation::new(provider, Vec::new(), ConversationConfig::new("You count."));
        talk.send("add two", None).unwrap();
        talk
    };
    let kinds = [ProviderKind::Anthropic, ProviderKind::OpenAi, ProviderKind::Gemini, ProviderKind::OpenCode];
    for (at, kind) in kinds.into_iter().enumerate() {
        let mut talk = start(kind);
        within("it begins", &|| began.load(Ordering::SeqCst) > at);
        std::thread::sleep(Duration::from_millis(50));
        assert!(talk.cancel());
        within("the app hangs up", &|| ended.load(Ordering::SeqCst) > at);
    }

    let (url, seen) = stand_in(|_, _| (529, r#"{"error":{"type":"overloaded_error","message":"Overloaded"}}"#.into()));
    service::send_to(Some(url));
    let mut talk = start(ProviderKind::Anthropic);
    within("the first try", &|| !seen.lock().unwrap().is_empty());
    std::thread::sleep(Duration::from_millis(100));
    assert!(talk.cancel());
    // The next try would come two seconds after the first.
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(seen.lock().unwrap().len(), 1, "a stopped request is not sent again");
    service::send_to(None);
}

/// Looking at a list changes nothing the person chose, also when the list lacks it: services
/// take ids they do not list.
#[test]
fn a_chosen_model_stays_until_the_person_changes_it() {
    let _alone = alone();
    let (url, seen) = stand_in(|head, _| {
        let row = |id: &str, day: i64| json!({"id": id, "name": id, "created": day, "endpoints": ["/api/v1/messages"], "supported_parameters": ["tools"]});
        let list = json!({"data": [row("anthropic/claude-opus-5.6", 1), row("openai/gpt-6.3-astra", 2)]});
        (200, if head.starts_with("get") { list.to_string() } else { recorded("messages-done") })
    });
    service::send_to(Some(url));
    let ask = |id: Option<&str>, why| {
        let wanted = id.map(|id| Model::known(ProviderKind::OpenRouter, id));
        http::finish(connect::connect(ProviderKind::OpenRouter, ApiKey::new("k"), "", wanted, why)).unwrap()
    };
    let mine = Some("openai/gpt-6.3-astra:nitro");
    let looked = ask(mine, Why::Look);
    assert_eq!(looked.model.unwrap().id, mine.unwrap());
    assert!(looked.trouble.unwrap().contains("isn't in this service's list"));
    assert!(seen.lock().unwrap().iter().all(|(head, _)| head.starts_with("get")), "looking asks no model");
    // Asked for, it is tried, and there is nothing to say when it answers.
    let checked = ask(mine, Why::Check);
    assert_eq!((checked.model.unwrap().id.as_str(), checked.trouble), (mine.unwrap(), None));
    // A new key, or no choice yet, gets a good first one.
    for found in [ask(mine, Why::Connect), ask(None, Why::Look)] {
        assert_eq!((found.model.unwrap().id.as_str(), found.trouble), ("anthropic/claude-opus-5.6", None));
    }
    service::send_to(None);
}

/// Pieces of one call belong together also when each carries an id of its own.
#[test]
fn a_call_whose_pieces_change_their_id_keeps_its_input() {
    let piece = |id: &str, function: Value| json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": id, "function": function}]}}]});
    let pieces = [
        piece("a", json!({"name": "add", "arguments": "{\"n\""})),
        piece("b", json!({"arguments": ": 2}"})),
        piece("c", json!({"name": "add", "arguments": "{}"})),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ];
    let stream: String = pieces.iter().map(|piece| format!("data: {piece}\n\n")).collect();
    let read = read_recorded(Api::Chat, stream.as_bytes(), &mut |_| true).unwrap();
    let inputs: Vec<&Value> = read.content.iter().map(|b| &b["input"]).collect();
    assert_eq!(inputs, [&json!({"n": 2}), &json!({})], "a piece that names a tool again begins another call");
}

/// A service may repeat the key in what it says. A site's visitors see only our words.
#[test]
fn a_site_s_key_does_not_reach_its_visitors() {
    let _alone = alone();
    let secret = "sk-made-up-operator-secret-0123456789";
    for (status, code) in [(401, "invalid_api_key"), (400, "bad_header"), (403, "forbidden")] {
        let (url, _) = stand_in(move |_, _| {
            (status, json!({"error": {"code": code, "message": format!("Refused: {secret}.")}}).to_string())
        });
        service::send_to(Some(url));
        let model = Model::known(ProviderKind::OpenAi, "gpt-6.3-astra");
        let provider = Arc::new(HttpProvider::new(ProviderKind::OpenAi, ApiKey::new(secret), model, ""));
        let chat = wire::ChatRequest {
            system: "s".into(),
            tools: Vec::new(),
            messages: vec![Message::user_text(&["hi"])],
            effort: wire::Effort::Low,
            max_tokens: 100,
        };
        let mut lines = Vec::new();
        relay::serve(provider, chat, &mut |line| {
            lines.push(line.to_owned());
            true
        });
        service::send_to(None);
        let said = lines.concat();
        assert!(said.contains("ChatGPT") && !said.contains("operator-secret"), "{status}: {said}");
    }
}
