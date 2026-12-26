//! Every service's format against a stand-in for the service: what the app sends, and what it
//! makes of the reply. The replies are the streams each service documents, cut anywhere.

use serde_json::{Value, json};
use soliddraft_assistant::formats::Api;
use soliddraft_assistant::provider::read_recorded;
use soliddraft_assistant::tools::schema::{integer, object};
use soliddraft_assistant::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};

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
        let model = Model::known(kind, id);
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
    let ask = |kind, key: &str, wanted| http::finish(connect::connect(kind, ApiKey::new(key), "", wanted, true));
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
    http::finish(connect::connect(ProviderKind::OpenAi, ApiKey::new("good"), "", None, false)).unwrap();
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
    // The test asks for little, and never tells the service what the person is making.
    let asked: Vec<Value> = seen.lock().unwrap().iter().map(|(_, b)| b.clone()).filter(|b| !b.is_null()).collect();
    assert!(asked.iter().all(|b| b.get("tools").is_none()), "{asked:?}");
    let nothing =
        http::finish(connect::connect(ProviderKind::Other, None, "http://127.0.0.1:9/v1", None, true)).unwrap_err();
    assert!(nothing.contains("Nothing answers at http://127.0.0.1:9/v1"), "{nothing}");
    assert!(
        connect::at_a_glance(ProviderKind::OpenAi, "sk-ant-api03-x").unwrap().contains("Paste it on the Claude card")
    );
    assert!(connect::at_a_glance(ProviderKind::Anthropic, "sk-ant-oat01-x").unwrap().contains("API key instead"));
    assert_eq!(connect::at_a_glance(ProviderKind::Anthropic, "sk-ant-api03-x"), None);
}
