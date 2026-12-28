//! Connecting an AI through the real window, against stand-ins for the services: Preferences,
//! AI and the assistant panel, with the pointer and the keyboard.
//!
//! `AI_PROOF_DIR` keeps pictures of the page at 1280 and 1440 wide, light and dark.

#[path = "support/ui.rs"]
mod ribbon;

use egui::{Key, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ribbon::App;
use serde_json::{Value, json};
use soliddraft_app::ai::{Act, agents};
use soliddraft_app::app::{Automation, SolidDraftApp};
use soliddraft_app::{preferences, settings, theme};
use soliddraft_assistant::mcp::HttpClient;
use soliddraft_assistant::{ProviderKind, key, service};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};

const CLAUDE_KEY: &str = "sk-ant-api03-a-good-key-for-claude-7Qx2";
const GEMINI_KEY: &str = "AIzaSy-a-good-key-for-gemini-m4Rk";

fn stream(name: &str) -> String {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../soliddraft-assistant/tests/streams");
    std::fs::read_to_string(format!("{dir}/{name}.sse")).unwrap()
}

/// What each service says. A key is good when it holds the word.
fn answer(head: &str, body: &Value) -> (u16, String) {
    let (get, to) = (head.starts_with("get"), |kind: &str| head.contains(&format!(" /{kind}/")));
    if !head.contains("good-key") && !to("other") {
        return (
            401,
            json!({"error": {"code": "invalid_api_key", "type": "authentication_error", "message": "no"}}).to_string(),
        );
    }
    // One that takes its time, so there is time to change one's mind.
    let said = body.to_string();
    if head.contains("slow") {
        std::thread::sleep(std::time::Duration::from_millis(1500));
    } else if said.contains("slowly") && !said.contains("remember") {
        std::thread::sleep(std::time::Duration::from_secs(4));
    }
    let done = |name: &str| (200, stream(name));
    match () {
        () if head.contains("no-credit") && !get => (
            400,
            json!({"error": {"type": "invalid_request_error", "message": "Your credit balance is too low"}})
                .to_string(),
        ),
        () if to("anthropic") && get => {
            let row = |id: &str, name: &str, day: &str| json!({"id": id, "display_name": name, "created_at": day, "max_tokens": 128000});
            (
                200,
                json!({"data": [
                    row("claude-opus-5-6", "Claude Opus 5.6", "2026-12-21T00:00:00Z"),
                    row("claude-sonnet-5-6", "Claude Sonnet 5.6", "2026-12-21T00:00:00Z"),
                    row("claude-haiku-5-5", "Claude Haiku 5.5", "2026-10-07T00:00:00Z"),
                ]})
                .to_string(),
            )
        }
        () if to("anthropic") => done("messages-done"),
        () if to("gemini") && get => {
            let row = |id: &str, name: &str| json!({"name": format!("models/{id}"), "displayName": name, "supportedGenerationMethods": ["generateContent"]});
            (
                200,
                json!({"models": [row("gemini-helium", "Gemini Helium"), row("gemini-4-neon", "Gemini Neon")]})
                    .to_string(),
            )
        }
        () if to("gemini") => done("interactions-done"),
        () if to("openai") && get => (
            200,
            json!({"data": [{"id": "gpt-6.3-astra", "created": 9}, {"id": "gpt-6-luna", "created": 8}]}).to_string(),
        ),
        () if to("openai") => {
            done(if body.to_string().contains("total") { "responses-done" } else { "responses-tool" })
        }
        () if to("openrouter") => {
            let row = json!({"id": "anthropic/claude-opus-5.6", "name": "Anthropic: Claude Opus 5.6", "created": 1,
                "endpoints": ["/api/v1/messages"], "supported_parameters": ["tools"]});
            (200, json!({ "data": [row] }).to_string())
        }
        () if get => (200, json!({"data": [{"id": "qwen3.8:14b"}, {"id": "llama-local"}]}).to_string()),
        () => done("chat-local-done"),
    }
}

/// The first line of each request, and its body.
type Seen = Arc<Mutex<Vec<(String, Value)>>>;

/// Stands in for every service at one address.
fn services() -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Seen::default();
    let kept = seen.clone();
    std::thread::spawn(move || {
        for connection in listener.incoming() {
            let (connection, kept) = (connection.unwrap(), kept.clone());
            std::thread::spawn(move || serve(connection, &kept));
        }
    });
    (url, seen)
}

fn serve(connection: TcpStream, seen: &Seen) {
    reply(connection, seen, answer);
}

/// Reads one request, notes it, and answers it.
fn reply(mut connection: TcpStream, seen: &Seen, answer: impl Fn(&str, &Value) -> (u16, String)) {
    let mut reader = BufReader::new(connection.try_clone().unwrap());
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
            break;
        }
        head.push_str(&line);
    }
    let low = head.to_lowercase();
    let length = low.lines().find_map(|l| l.strip_prefix("content-length:")).map_or(0, |v| v.trim().parse().unwrap());
    let mut body = vec![0; length];
    let _ = reader.read_exact(&mut body);
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    seen.lock().unwrap().push((head.lines().next().unwrap_or_default().to_owned(), body.clone()));
    let (status, text) = answer(&low, &body);
    let _ =
        write!(connection, "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}", text.len());
}

fn launch(width: f32, mode: theme::Mode) -> App {
    launch_with(width, Automation { theme: Some(mode), ..Automation::default() })
}

fn launch_with(width: f32, automation: Automation) -> App {
    let mut app = Harness::builder()
        .with_size(vec2(width, 900.0))
        .with_pixels_per_point(1.0)
        .with_step_dt(1.0 / 60.0)
        .renderer(ribbon::render_steps::renderer())
        .build_eframe(move |cc| SolidDraftApp::new(cc, soliddraft_app::startup::demo_document(), automation));
    app.run_steps(20);
    app
}

fn wait(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    for _ in 0..600 {
        app.run_steps(2);
        if done(app) {
            app.run_steps(4);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    app.render().unwrap().save(std::env::temp_dir().join("ai-settings-failure.png")).unwrap();
    let chat = &app.state().state.chat;
    let said: Vec<_> = chat.messages.iter().rev().take(4).map(|m| (m.role, m.text.as_str())).collect();
    let focused = app.query_by_label("Command line").map(|line| (line.is_focused(), line.value()));
    panic!("never: {what}; busy {}, last {said:?}, command line {focused:?}", chat.busy());
}

/// What a program on another thread answers. The window answers each of its requests as it draws,
/// so it goes on drawing until the program is done: connecting alone takes two requests.
fn finish<T>(app: &mut App, what: &str, program: std::thread::JoinHandle<T>) -> T {
    wait(app, what, |_| program.is_finished());
    program.join().unwrap()
}

fn click(app: &mut App, label: &str) {
    app.get_by_label(label).scroll_to_me();
    app.run_steps(6);
    let at = app.get_by_label(label).rect().center();
    ribbon::click_at(app, at);
    app.run_steps(6);
}

fn paste(app: &mut App, text: &str) {
    app.event(egui::Event::Paste(text.into()));
    app.run_steps(2);
}

fn shows(app: &App, text: &str) -> bool {
    app.query_by_label_contains(text).is_some()
}

/// Keeps a picture when asked for one.
fn picture(app: &mut App, name: &str) {
    if let Some(dir) = std::env::var_os("AI_PROOF_DIR") {
        std::fs::create_dir_all(&dir).unwrap();
        app.render().unwrap().save(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
    }
}

/// The settings folder, the keys and the services' address are the whole process's.
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn an_ai_is_connected_switched_and_disconnected_in_the_window() {
    let _alone = alone();
    let dir = std::env::temp_dir().join(format!("soliddraft-ai-settings-{}", std::process::id()));
    let looks = [
        ("1440-light", 1440.0, theme::Mode::Light),
        ("1280-dark", 1280.0, theme::Mode::Dark),
        ("1280-light", 1280.0, theme::Mode::Light),
        ("1440-dark", 1440.0, theme::Mode::Dark),
    ];
    let pictured = std::env::var_os("AI_PROOF_DIR").is_some();
    for (look, width, mode) in looks.into_iter().take(if pictured { 4 } else { 1 }) {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        soliddraft_app::file::set_config_dir(Some(dir.clone()));
        key::use_vault(Some(Arc::new(key::Memory::default())));
        let (url, seen) = services();
        service::send_to(Some(url));
        // A port of this run's own, since the machine may run others.
        agents::use_port(TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port());
        let mut app = launch(width, mode);
        connect_and_use(&mut app, look, &seen);
        let saved = std::fs::read_to_string(dir.join("settings.json")).unwrap();
        for secret in [CLAUDE_KEY, GEMINI_KEY] {
            assert!(!saved.contains(secret) && !saved.contains(&secret[secret.len() - 6..]), "no key in the settings");
        }
        assert!(seen.lock().unwrap().iter().all(|(line, _)| !line.contains("good-key")), "no key in an address");
        drop(app);
        service::send_to(None);
        key::use_vault(None);
        soliddraft_app::file::set_config_dir(None);
    }
}

fn connect_and_use(app: &mut App, look: &str, seen: &Seen) {
    let found = preferences::search("ollama");
    assert!(found.iter().any(|hit| hit.page == preferences::AI), "the page is found by what it connects");
    // Asking with nothing connected leads to the page.
    ribbon::type_command(app, "ai");
    app.run_steps(8);
    assert!(app.query_by_label("AI in use: Connect an AI").is_some());
    picture(app, &format!("{look}-0-panel-nothing-connected"));
    app.get_by_label("Command line").type_text("add a boss");
    app.run_steps(2);
    app.key_press(Key::Enter);
    app.run_steps(8);
    assert_eq!(app.state().preferences.as_ref().map(|p| p.page), Some(preferences::AI));
    picture(app, &format!("{look}-1-nothing-connected"));

    // A wrong key says so in words, and stays on the card.
    click(app, "Connect Claude");
    paste(app, "sk-ant-api03-this-is-the-wrong-one");
    wait(app, "the wrong key is refused", |app| shows(app, "Claude doesn't know this key"));
    picture(app, &format!("{look}-2-wrong-key"));
    assert!(key::find(ProviderKind::Anthropic, true).is_none(), "a key that doesn't work is not kept");

    // Pasting a good one is all it takes.
    let field = app.get_by_label("Claude key").rect().center();
    ribbon::click_at(app, field);
    app.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    paste(app, CLAUDE_KEY);
    wait(app, "Claude connects", |app| shows(app, "Connected · key ••••7Qx2"));
    assert!(app.query_by_label("Claude model: Claude Opus 5.6").is_some(), "a good model is chosen");
    assert!(app.query_by_label("Use Claude").is_none() && app.query_by_label("Claude is in use").is_some());

    // A key pasted on the wrong card, then the right one; the first service stays in use.
    click(app, "Connect ChatGPT");
    paste(app, CLAUDE_KEY);
    wait(app, "the mix-up is named", |app| shows(app, "This looks like a key for Claude"));
    // Cancelling while a good key is tried leaves the service unconnected and the key unkept.
    let field = app.get_by_label("ChatGPT key").rect().center();
    ribbon::click_at(app, field);
    app.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    paste(app, "sk-proj-a-slow-good-key-0000");
    let asked = |seen: &Seen| seen.lock().unwrap().iter().any(|(line, _)| line.contains("/openai/"));
    wait(app, "ChatGPT is asked", |_| asked(seen));
    click(app, "Cancel ChatGPT");
    std::thread::sleep(std::time::Duration::from_millis(1700));
    app.run_steps(8);
    assert!(app.query_by_label("Connect ChatGPT").is_some() && !shows(app, "0000"));
    assert!(key::find(ProviderKind::OpenAi, true).is_none(), "a key whose trial was cancelled is not kept");
    assert!(seen.lock().unwrap().iter().all(|(line, _)| !line.starts_with("POST /openai/")), "the trial ended");
    click(app, "Connect Gemini");
    picture(app, &format!("{look}-3-paste-here"));
    paste(app, GEMINI_KEY);
    wait(app, "Gemini connects", |app| shows(app, "Connected · key ••••m4Rk"));
    assert!(app.query_by_label("Use Gemini").is_some());

    // An address on this computer, typed, with no key.
    click(app, "Connect Other");
    app.get_by_label("Address").type_text("localhost:11434/v1");
    app.run_steps(2);
    app.key_press(Key::Enter);
    wait(app, "the local models connect", |app| shows(app, "Connected · no key needed"));
    assert!(app.query_by_label("Other model: qwen3.8:14b").is_some());

    // An account without credit is connected, and says what to do.
    click(app, "Connect OpenRouter");
    paste(app, "sk-or-v1-good-key-no-credit-0000");
    wait(app, "the empty account is named", |app| shows(app, "the account has no credit"));
    picture(app, &format!("{look}-4-several-connected"));
    click(app, "Disconnect OpenRouter");
    assert!(app.query_by_label("Connect OpenRouter").is_some());
    assert!(key::find(ProviderKind::OpenRouter, true).is_none(), "the key is forgotten");

    // The model list.
    click(app, "Claude model: Claude Opus 5.6");
    picture(app, &format!("{look}-5-models"));
    click(app, "Claude Sonnet 5.6");
    assert_eq!(settings::assistant().model(ProviderKind::Anthropic).id, "claude-sonnet-5-6");

    // The way down to the agents, and no Cancel that would seem to take a key back.
    assert!(app.query_by_label("Done").is_some() && app.query_by_label("Apply").is_none());
    app.get_by_label("Claude is in use").scroll_to_me();
    app.run_steps(8);
    click(app, "Use your own agent ↓");
    app.run_steps(20);
    let window = ribbon::window(app);
    let agents = app.get_by_label("Use your own agent").rect();
    assert!(window.contains(agents.center()) && agents.top() < 500.0, "the page went to the agents: {agents:?}");

    // An agent: copying its line lets agents in, and its light turns on when it comes.
    click(app, "Copy for Claude Code");
    assert!(app.query_by_label("Copied for Claude Code").is_some());
    assert!(
        agents::AGENTS[0]
            .text()
            .starts_with("claude mcp add --scope user --transport http soliddraft http://127.0.0.1:")
    );
    assert!(settings::assistant().agents, "the choice is kept");
    // One that lacks the key at the end of its address, as a line from before would.
    let port = app.state().state.chat.mcp.as_ref().unwrap().server.addr().port();
    assert!(agents::AGENTS[0].text().ends_with(&format!(":{port}/mcp/{}", agents::token())));
    let old = format!("http://127.0.0.1:{port}/mcp");
    assert!(HttpClient::connect(&old, "cursor-vscode").is_err());
    wait(app, "its light says so", |app| shows(app, "Came without SolidDraft's key"));
    let address = app.state().state.chat.mcp.as_ref().expect("agents are let in").server.url();
    let agent = std::thread::spawn(move || HttpClient::connect(&address, "claude-code").map(|(client, _)| client));
    wait(app, "the light turns on", |app| shows(app, "Claude Code is connected"));
    let mut agent = finish(app, "the agent has connected", agent).unwrap();
    app.get_by_label("Copy for Claude Desktop").scroll_to_me();
    app.run_steps(8);
    picture(app, &format!("{look}-6-agents"));
    let summary = std::thread::spawn(move || agent.call_tool("model_summary", json!({})).unwrap());
    assert_eq!(finish(app, "the agent reads the part", summary)["isError"], false);

    // The panel answers with the service in use, and changes to another from its header.
    click(app, "Close window");
    ribbon::type_command(app, "ai");
    app.run_steps(8);
    let ask = |app: &mut App, text: &str| {
        let before = app.state().state.chat.messages.len();
        app.get_by_label("Command line").type_text(text);
        app.run_steps(2);
        app.key_press(Key::Enter);
        wait(app, "an answer", |app| {
            let chat = &app.state().state.chat;
            chat.messages.len() >= before + 2 && !chat.busy()
        });
        app.state().state.chat.messages.last().unwrap().text.clone()
    };
    assert_eq!(ask(app, "how many?"), "Done: 2.");
    let picker = app.get_by_label("AI in use: Claude · Claude Sonnet 5.6").rect().center();
    ribbon::click_at(app, picker);
    app.run_steps(8);
    picture(app, &format!("{look}-7-panel-switch"));
    let gemini = app.get_by_label("Gemini").rect().center();
    ribbon::click_at(app, gemini);
    app.run_steps(8);
    assert!(app.query_by_label("AI in use: Gemini · Gemini Helium").is_some());
    assert_eq!(ask(app, "and with this one?"), "Done: 2.");
    picture(app, &format!("{look}-8-panel-answer"));
    assert_eq!(settings::assistant().provider, Some(ProviderKind::Gemini));

    // Opening the page reads the lists. An answer that is running goes on, whatever they say.
    {
        let state = &mut app.state_mut().state;
        state.ai.cards.clear();
        state.ai.settings.models.get_mut(&ProviderKind::Gemini).unwrap().effort = false;
    }
    app.get_by_label("Command line").type_text("answer slowly");
    app.run_steps(2);
    app.key_press(Key::Enter);
    app.run_steps(4);
    app.state_mut().state.ai(Act::Open);
    wait(app, "the lists arrive", |app| {
        app.state().state.ai.cards.get(&ProviderKind::Gemini).is_some_and(|c| c.models.is_some())
    });
    assert!(app.state().state.chat.busy(), "the answer is still on its way");
    wait(app, "the answer", |app| !app.state().state.chat.busy());
    let messages = &app.state().state.chat.messages;
    assert_eq!(messages.last().unwrap().text, "Done: 2.");
    assert!(messages.iter().all(|m| m.text != "Stopped."));

    // Everything disconnected and one connected again: the conversation goes on.
    for name in ["Claude", "Gemini", "Other"] {
        click(app, &format!("Disconnect {name}"));
    }
    assert!(app.state().state.ai.in_use().is_none());
    click(app, "Connect Claude");
    paste(app, CLAUDE_KEY);
    wait(app, "Claude connects again", |app| shows(app, "Connected · key ••••7Qx2"));
    click(app, "Close window");
    // The panel closes when nothing is typed in it for a while.
    if !app.state().state.command_line.session_open {
        ribbon::type_command(app, "ai");
        app.run_steps(8);
    }
    assert_eq!(ask(app, "do you remember?"), "Done: 2.");
    let last = seen.lock().unwrap().last().unwrap().1.to_string();
    assert!(last.contains("do you remember?") && last.contains("how many?"), "{last}");
}

/// A service that lists no models has answered: the panel's menu asks it once, offers a field for
/// a name, and tries that name. And a run started with `--mcp` shows the agent that comes.
#[test]
fn a_service_without_a_list_is_asked_once_and_a_run_for_agents_shows_them() {
    let _alone = alone();
    let dir = std::env::temp_dir().join(format!("soliddraft-ai-no-list-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    soliddraft_app::file::set_config_dir(Some(dir.clone()));
    key::use_vault(Some(Arc::new(key::Memory::default())));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = Seen::default();
    let kept = seen.clone();
    std::thread::spawn(move || {
        for connection in listener.incoming() {
            reply(connection.unwrap(), &kept, |head, body| match body {
                _ if head.starts_with("get") => (404, "404 page not found".into()),
                body if body["model"].is_string() => (200, stream("chat-local-done")),
                _ => (400, json!({"error": {"message": "messages is required"}}).to_string()),
            });
        }
    });
    let mut app = launch(1440.0, theme::Mode::Light);
    app.state_mut().state.ai(Act::Connect { kind: ProviderKind::Other, key: None, address });
    wait(&mut app, "it connects", |app| app.state().state.ai.in_use() == Some(ProviderKind::Other));
    ribbon::type_command(&mut app, "ai");
    app.run_steps(8);
    let picker = app.get_by_label_contains("AI in use:").rect().center();
    ribbon::click_at(&mut app, picker);
    app.run_steps(8);
    let before = seen.lock().unwrap().len();
    for _ in 0..60 {
        app.run_steps(2);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(seen.lock().unwrap().len(), before, "an open menu asks nothing more");
    app.get_by_label("Model name").type_text("mine");
    app.run_steps(2);
    app.key_press(Key::Enter);
    wait(&mut app, "the name is tried", |_| seen.lock().unwrap().iter().any(|(_, body)| body["model"] == "mine"));
    wait(&mut app, "it is in use", |app| app.query_by_label("AI in use: Other · mine").is_some());
    drop(app);

    let automation = Automation { mcp_port: Some(0), connect_assistant: true, ..Automation::default() };
    let mut app = launch_with(1440.0, automation);
    let server = app.state().state.chat.mcp.as_ref().expect("--mcp lets agents in").server.url();
    let agent = std::thread::spawn(move || HttpClient::connect(&server, "claude-code").map(|(client, _)| client));
    app.state_mut().state.ai(Act::Open);
    wait(&mut app, "its light turns on", |app| shows(app, "Claude Code is connected"));
    assert!(shows(&app, "On for this run"));
    click(&mut app, "Copy for Codex");
    assert!(!settings::assistant().agents, "copying in such a run does not let agents in for good");
    let _ = finish(&mut app, "the agent has connected", agent).unwrap();
    drop(app);
    key::use_vault(None);
    soliddraft_app::file::set_config_dir(None);
    let _ = std::fs::remove_dir_all(dir);
}
