//! The Model Context Protocol server: the same [`ToolHost`] the assistant uses, served
//! to outside agents such as Claude Code.
//!
//! Only the tools part of the protocol is implemented: `initialize`, `ping`,
//! `tools/list` and `tools/call`. Two transports: newline-delimited JSON-RPC on
//! stdin and stdout ([`serve_stdio`]) for the headless command line, and Streamable
//! HTTP on a loopback port ([`HttpServer`]) for the running app. The HTTP server hands
//! each message to the caller through a channel, so the app runs the tools on its own
//! thread, next to its document.

use crate::tools::{Caller, ToolHost, call_checked, clip_error};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Protocol versions this server speaks, newest first.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// One client's view of the server: what it said in `initialize`.
pub struct McpSession {
    name: String,
    version: String,
    instructions: String,
    client: String,
}

impl McpSession {
    /// A session for a server called `name` at `version`, with `instructions` for the client.
    pub fn new(name: &str, version: &str, instructions: &str) -> Self {
        Self { name: name.into(), version: version.into(), instructions: instructions.into(), client: "unknown".into() }
    }

    /// The client's name from `initialize`.
    pub fn client(&self) -> &str {
        &self.client
    }

    /// Says who the next messages are from, on a server several clients share.
    pub fn set_client(&mut self, client: &str) {
        client.clone_into(&mut self.client);
    }

    /// Handles one JSON-RPC message or batch. Returns the response, or `None` for
    /// notifications and responses.
    pub fn handle(&mut self, host: &mut dyn ToolHost, message: Value) -> Option<Value> {
        match message {
            // An empty batch is an invalid request, and the client waits for the answer.
            Value::Array(batch) if batch.is_empty() => {
                Some(error_reply(Value::Null, -32600, "invalid request: empty batch"))
            }
            Value::Array(batch) => {
                let replies: Vec<Value> = batch.into_iter().filter_map(|m| self.handle_one(host, m)).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            m => self.handle_one(host, m),
        }
    }

    /// Handles one line of text: parses it, or answers with a parse error.
    pub fn handle_text(&mut self, host: &mut dyn ToolHost, text: &str) -> Option<Value> {
        match serde_json::from_str::<Value>(text) {
            Ok(v) => self.handle(host, v),
            Err(e) => Some(error_reply(Value::Null, -32700, &format!("parse error: {e}"))),
        }
    }

    fn handle_one(&mut self, host: &mut dyn ToolHost, msg: Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            // A response from the client, or junk: nothing to answer unless it had an id.
            return id
                .filter(|_| msg.get("result").is_none() && msg.get("error").is_none())
                .map(|id| error_reply(id, -32600, "invalid request"));
        };
        let Some(id) = id else {
            // Notifications, such as notifications/initialized, need no answer.
            return None;
        };
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            "initialize" => {
                if let Some(name) = params["clientInfo"]["name"].as_str() {
                    self.client = name.to_owned();
                }
                let asked = params["protocolVersion"].as_str().unwrap_or_default();
                let version = PROTOCOL_VERSIONS.iter().find(|v| **v == asked).copied().unwrap_or(PROTOCOL_VERSIONS[0]);
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": self.name, "version": self.version },
                    "instructions": self.instructions,
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({
                "tools": host.tools().into_iter().map(|t| json!({
                    "name": t.name,
                    "description": t.description,
                    "inputSchema": t.input_schema,
                })).collect::<Vec<_>>()
            })),
            "tools/call" => match params["name"].as_str() {
                None => Err((-32602, "tools/call needs a tool name".to_owned())),
                Some(name) if !host.tools().iter().any(|t| t.name == name) => {
                    Err((-32602, format!("unknown tool `{name}`")))
                }
                Some(name) => {
                    let args = match params.get("arguments") {
                        Some(Value::Null) | None => json!({}),
                        Some(a) => a.clone(),
                    };
                    let caller = Caller::Mcp { client: self.client.clone() };
                    let out = call_checked(host, name, args, &caller);
                    let mut result = json!({
                        "content": [{ "type": "text", "text": out.content }],
                        "isError": out.is_error,
                    });
                    if let (Some(png), Some(content)) = (&out.image, result["content"].as_array_mut()) {
                        content.push(json!({ "type": "image", "data": png, "mimeType": "image/png" }));
                    }
                    if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(&out.content) {
                        result["structuredContent"] = v;
                    }
                    Ok(result)
                }
            },
            other => Err((-32601, format!("method `{other}` is not supported"))),
        };
        Some(match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err((code, msg)) => error_reply(id, code, &msg),
        })
    }
}

fn error_reply(id: Value, code: i64, message: &str) -> Value {
    let message = clip_error(message.to_owned());
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// Serves MCP on stdin and stdout until stdin closes. Logs must go to stderr.
pub fn serve_stdio(session: &mut McpSession, host: &mut dyn ToolHost) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    serve_lines(session, host, stdin.lock(), &mut stdout)
}

/// The longest message either transport takes: a line on stdin or an HTTP body.
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

/// Serves newline-delimited JSON-RPC from `input` to `output`. A line that is not UTF-8,
/// not JSON or longer than [`MAX_MESSAGE`] is answered with an error and the loop goes
/// on: only the end of `input` or a failed read or write ends it.
pub fn serve_lines(
    session: &mut McpSession,
    host: &mut dyn ToolHost,
    mut input: impl BufRead,
    output: &mut impl Write,
) -> std::io::Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = (&mut input).take(MAX_MESSAGE as u64 + 1).read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(());
        }
        let reply = if line.len() > MAX_MESSAGE && line.last() != Some(&b'\n') {
            // No end of line within the limit: throw the rest of this line away.
            loop {
                let buffered = input.fill_buf()?;
                let Some(end) = buffered.iter().position(|b| *b == b'\n') else {
                    let n = buffered.len();
                    if n == 0 {
                        break;
                    }
                    input.consume(n);
                    continue;
                };
                input.consume(end + 1);
                break;
            }
            Some(error_reply(Value::Null, -32600, "invalid request: the message is too long"))
        } else {
            match std::str::from_utf8(&line) {
                Ok(text) if text.trim().is_empty() => continue,
                Ok(text) => session.handle_text(host, text),
                Err(e) => {
                    Some(error_reply(Value::Null, -32700, &format!("parse error: the message is not UTF-8: {e}")))
                }
            }
        };
        if let Some(reply) = reply {
            writeln!(output, "{reply}")?;
            output.flush()?;
        }
    }
}

/// One message from an HTTP client, waiting for the app to answer it.
pub struct HttpCall {
    /// The JSON-RPC message or batch.
    pub message: Value,
    /// The client that sent it, by the name it gave.
    pub client: Option<String>,
    reply: Sender<Option<Value>>,
}

impl HttpCall {
    /// Sends the answer back to the client; `None` for notifications.
    pub fn respond(self, reply: Option<Value>) {
        let _ = self.reply.send(reply);
    }
}

/// A Streamable HTTP endpoint at `http://127.0.0.1:<port>/mcp/<token>`. Every program and
/// every account on the computer can reach a port, so only one that was given the token may use
/// it: at the end of the address, or as an `Authorization: Bearer` header.
pub struct HttpServer {
    addr: SocketAddr,
    token: Arc<str>,
    stop: Arc<AtomicBool>,
    clients: Arc<Clients>,
}

/// A client of the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Client {
    /// The name it gave itself, such as `claude-code`.
    pub name: String,
    /// When it last sent anything.
    pub last: Instant,
    /// How many event streams it holds open. Most clients hold one for as long as they run.
    pub streams: usize,
}

impl Client {
    /// Whether it is there now: it holds a stream, or was heard from within the minute.
    pub fn is_here(&self) -> bool {
        self.streams > 0 || self.last.elapsed() < Duration::from_secs(60)
    }
}

/// Who has connected, by the session id each was given. The id starts with the client's own
/// name, so a client that stays open while the app restarts is known again.
#[derive(Default)]
struct Clients {
    here: Mutex<HashMap<String, Client>>,
    /// The names of those that came without the token, and when they last did.
    turned_away: Mutex<HashMap<String, Instant>>,
}

/// The header that carries a session id.
const SESSION: &str = "mcp-session-id";
/// The most clients remembered; the one longest silent goes first.
const MAX_CLIENTS: usize = 64;

impl Clients {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Client>> {
        self.here.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new client's session id.
    fn welcome(&self, name: &str) -> String {
        let id = format!("{}.{}", plain(name), crate::key::fresh_id());
        self.heard(&id);
        id
    }

    /// Notes that a client came without the token.
    fn turn_away(&self, name: &str) {
        let mut away = self.turned_away.lock().unwrap_or_else(|e| e.into_inner());
        let name = plain(name);
        if away.len() < MAX_CLIENTS || away.contains_key(&name) {
            away.insert(name, Instant::now());
        }
    }

    /// Notes that a client is there, and gives its name.
    fn heard(&self, id: &str) -> Option<String> {
        let (name, _) = id.rsplit_once('.').filter(|(name, _)| !name.is_empty() && id.len() <= 100)?;
        let mut clients = self.lock();
        if !clients.contains_key(id) && clients.len() >= MAX_CLIENTS {
            let oldest =
                clients.iter().filter(|(_, c)| c.streams == 0).min_by_key(|(_, c)| c.last).map(|(id, _)| id.clone());
            clients.remove(&oldest?);
        }
        let new = || Client { name: name.to_owned(), last: Instant::now(), streams: 0 };
        clients.entry(id.to_owned()).or_insert_with(new).last = Instant::now();
        Some(name.to_owned())
    }

    fn stream(&self, id: &str, opened: bool) {
        self.heard(id);
        if let Some(client) = self.lock().get_mut(id) {
            client.streams = if opened { client.streams + 1 } else { client.streams.saturating_sub(1) };
            // A client whose last stream closes has gone.
            if client.streams == 0
                && let Some(past) = client.last.checked_sub(Duration::from_secs(60))
            {
                client.last = past;
            }
        }
    }
}

/// A name a client gave, in the letters a header can carry.
fn plain(name: &str) -> String {
    let plain = |c: char| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' };
    name.chars().map(plain).take(40).collect()
}

impl HttpServer {
    /// Listens on `127.0.0.1:port` (0 picks a free port) for clients that have `token`. Calls
    /// arrive on the returned channel; `waker` runs after each one so an idle interface wakes
    /// to answer it.
    pub fn start(
        port: u16,
        token: &str,
        waker: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> std::io::Result<(Self, Receiver<HttpCall>)> {
        let token: Arc<str> = token.into();
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let clients = Arc::new(Clients::default());
        let (tx, rx) = channel();
        let (stopping, known, secret) = (stop.clone(), clients.clone(), token.clone());
        std::thread::Builder::new().name("mcp-http".into()).spawn(move || {
            for stream in listener.incoming() {
                if stopping.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let tx = tx.clone();
                let waker = waker.clone();
                let at = At { stop: stopping.clone(), clients: known.clone(), token: secret.clone() };
                let _ = std::thread::Builder::new().name("mcp-conn".into()).spawn(move || {
                    if let Err(e) = connection(stream, &tx, waker.as_deref(), &at) {
                        log::debug!("mcp connection closed: {e}");
                    }
                });
            }
        })?;
        Ok((Self { addr, token, stop, clients }, rx))
    }

    /// Everyone who has connected since the server started, the last heard from first.
    pub fn clients(&self) -> Vec<Client> {
        let mut clients: Vec<Client> = self.clients.lock().values().cloned().collect();
        clients.sort_by_key(|c| std::cmp::Reverse((c.streams > 0, c.last)));
        clients
    }

    /// The clients that came without the token since the server started, and when they last did.
    pub fn turned_away(&self) -> Vec<(String, Instant)> {
        let away = self.clients.turned_away.lock().unwrap_or_else(|e| e.into_inner());
        away.iter().map(|(name, at)| (name.clone(), *at)).collect()
    }

    /// The bound address.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The endpoint URL to give a client, with the token.
    pub fn url(&self) -> String {
        address(self.addr.port(), &self.token)
    }
}

/// The address of a server on this computer, with its token.
pub fn address(port: u16, token: &str) -> String {
    format!("http://127.0.0.1:{port}/mcp/{token}")
}

/// Whether two secrets are the same, in a time that does not tell how much of them is.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |different, (a, b)| different | (a ^ b)) == 0
}

/// The message to a client without the token.
const NO_TOKEN: &str = "SolidDraft did not let this program in: its address lacks the key at the end. Copy the line for \
                        this agent again from Preferences, AI, and add it in place of the old one.";

impl Drop for HttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept loop so it sees the flag.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
    }
}

/// The longest request line or header line, and the most header lines, a request may have.
const MAX_LINE: usize = 64 * 1024;
const MAX_HEADERS: usize = 100;

/// How long, and how many bytes, a refused client may go on sending before the server
/// closes on it.
const DRAIN_TIME: Duration = Duration::from_secs(2);
const DRAIN_BYTES: usize = MAX_MESSAGE;

/// One line of a request's head.
enum Head {
    Line(String),
    /// The client closed the connection.
    Closed,
    /// No end of line within [`MAX_LINE`] bytes.
    TooLong,
    /// The line is not UTF-8.
    NotText,
}

/// Reads a line of the head without letting a client make the server buffer more than
/// [`MAX_LINE`] bytes of it.
fn head_line(reader: &mut impl BufRead) -> std::io::Result<Head> {
    let mut bytes = Vec::new();
    if reader.by_ref().take(MAX_LINE as u64 + 1).read_until(b'\n', &mut bytes)? == 0 {
        return Ok(Head::Closed);
    }
    if bytes.len() > MAX_LINE && bytes.last() != Some(&b'\n') {
        return Ok(Head::TooLong);
    }
    Ok(String::from_utf8(bytes).map_or(Head::NotText, Head::Line))
}

/// What a connection shares with its server.
struct At {
    stop: Arc<AtomicBool>,
    clients: Arc<Clients>,
    token: Arc<str>,
}

/// Holds a client's event stream open until it goes. The app has nothing to say on it; a
/// client keeps it for as long as it runs, which is how the app knows it is there.
fn hold_stream(
    writer: &mut TcpStream,
    session: &str,
    at: &At,
    waker: Option<&(dyn Fn() + Send + Sync)>,
) -> std::io::Result<()> {
    writer.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n: open\n\n")?;
    let tell = |opened| {
        at.clients.stream(session, opened);
        if let Some(wake) = waker {
            wake();
        }
    };
    tell(true);
    writer.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut silent = 0;
    while !at.stop.load(Ordering::SeqCst) {
        match writer.read(&mut [0; 64]) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                silent += 1;
                if silent % 8 == 0 && writer.write_all(b": still here\n\n").is_err() {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    tell(false);
    Ok(())
}

/// Serves HTTP/1.1 requests on one connection until the client closes it.
fn connection(
    stream: TcpStream,
    tx: &Sender<HttpCall>,
    waker: Option<&(dyn Fn() + Send + Sync)>,
    at: &At,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(300)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
    loop {
        let request_line = match head_line(&mut reader)? {
            Head::Line(line) => line,
            Head::Closed => return Ok(()),
            Head::TooLong => return refuse(&mut writer, &mut reader, 431),
            Head::NotText => return refuse(&mut writer, &mut reader, 400),
        };
        let mut parts = request_line.split_whitespace();
        let (method, path) = (parts.next().unwrap_or_default().to_owned(), parts.next().unwrap_or_default().to_owned());
        let mut length = 0usize;
        let mut origin = None;
        let mut session: Option<String> = None;
        let mut bearer = None;
        let mut close = false;
        for headers in 0.. {
            let line = match head_line(&mut reader)? {
                Head::Line(line) => line,
                Head::Closed => return Ok(()),
                Head::TooLong => return refuse(&mut writer, &mut reader, 431),
                Head::NotText => return refuse(&mut writer, &mut reader, 400),
            };
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if headers >= MAX_HEADERS {
                return refuse(&mut writer, &mut reader, 431);
            }
            if let Some((k, v)) = line.split_once(':') {
                let v = v.trim();
                match k.to_ascii_lowercase().as_str() {
                    "content-length" => length = v.parse().unwrap_or(0),
                    "origin" => origin = Some(v.to_owned()),
                    SESSION => session = Some(v.to_owned()),
                    "authorization" => bearer = v.split_once(' ').map(|(_, token)| token.trim().to_owned()),
                    "connection" => close = v.eq_ignore_ascii_case("close"),
                    _ => {}
                }
            }
        }
        if length > MAX_MESSAGE {
            return refuse(&mut writer, &mut reader, 413);
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        let asked = path.split('?').next().unwrap_or_default();
        let in_path = asked.strip_prefix("/mcp/").filter(|token| !token.is_empty());
        let given = in_path.or(bearer.as_deref()).unwrap_or_default();
        // Browsers send Origin; only pages served from this machine may talk to the app.
        if origin.as_deref().is_some_and(|o| !local_origin(o)) {
            respond(&mut writer, 403, None, close)?;
        } else if in_path.is_none() && !matches!(asked, "/mcp" | "/mcp/") {
            respond(&mut writer, 404, None, close)?;
        } else if !same(given, &at.token) {
            let message: Value = serde_json::from_slice(&body).unwrap_or_default();
            let before = session.as_deref().and_then(|id| id.rsplit_once('.')).map(|(name, _)| name);
            let name = message["params"]["clientInfo"]["name"].as_str().or(before).filter(|n| !n.is_empty());
            at.clients.turn_away(name.unwrap_or("agent"));
            if let Some(w) = waker {
                w();
            }
            // Not 401: a client would then look for a page to sign in on.
            let id = message.get("id").cloned().unwrap_or_default();
            respond(&mut writer, 403, Some(&error_reply(id, -32001, NO_TOKEN)), close)?;
        } else if let ("GET", Some(session)) = (method.as_str(), &session) {
            return hold_stream(&mut writer, session, at, waker);
        } else if let ("DELETE", Some(session)) = (method.as_str(), &session) {
            at.clients.lock().remove(session);
            respond(&mut writer, 200, None, close)?;
        } else if method != "POST" {
            // A stream or a goodbye from a client that never gave its name.
            respond(&mut writer, 405, None, close)?;
        } else {
            let mut welcome = None;
            let reply = match serde_json::from_slice::<Value>(&body) {
                Err(e) => Some(error_reply(Value::Null, -32700, &format!("parse error: {e}"))),
                Ok(message) => {
                    let (rtx, rrx) = channel();
                    if message["method"] == "initialize" {
                        let name = message["params"]["clientInfo"]["name"].as_str().filter(|n| !n.is_empty());
                        welcome = Some(at.clients.welcome(name.unwrap_or("agent")));
                    }
                    let client = welcome.as_deref().or(session.as_deref()).and_then(|id| at.clients.heard(id));
                    if tx.send(HttpCall { message, client, reply: rtx }).is_err() {
                        respond(&mut writer, 503, None, true)?;
                        return Ok(());
                    }
                    if let Some(w) = waker {
                        w();
                    }
                    match rrx.recv_timeout(Duration::from_secs(120)) {
                        Ok(r) => r,
                        Err(_) => {
                            respond(&mut writer, 503, None, true)?;
                            return Ok(());
                        }
                    }
                }
            };
            match reply {
                Some(v) => respond_in(&mut writer, 200, Some(&v), close, welcome.as_deref())?,
                None => respond(&mut writer, 202, None, close)?,
            }
        }
        if close {
            return Ok(());
        }
    }
}

fn local_origin(origin: &str) -> bool {
    let host = origin.split("://").nth(1).unwrap_or(origin);
    let host = host
        .rsplit_once(':')
        .map(|(h, p)| if p.chars().all(|c| c.is_ascii_digit()) { h } else { host })
        .unwrap_or(host);
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// Answers a request the server will not read to its end, then closes the connection.
/// Closing on unread request bytes resets the connection, and Windows then drops the
/// answer before the client reads it. So the server stops writing, reads and discards
/// what the client still sends, for at most [`DRAIN_TIME`] and [`DRAIN_BYTES`], and only
/// then closes.
fn refuse(writer: &mut TcpStream, reader: &mut BufReader<TcpStream>, status: u16) -> std::io::Result<()> {
    respond(writer, status, None, true)?;
    writer.shutdown(Shutdown::Write)?;
    let deadline = Instant::now() + DRAIN_TIME;
    let mut sink = [0; 8192];
    let mut drained = 0;
    while drained < DRAIN_BYTES {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        reader.get_ref().set_read_timeout(Some(left))?;
        match reader.read(&mut sink) {
            Ok(0) => break,
            Ok(n) => drained += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    Ok(())
}

fn respond(w: &mut TcpStream, status: u16, body: Option<&Value>, close: bool) -> std::io::Result<()> {
    respond_in(w, status, body, close, None)
}

/// Answers, and gives a new client its session id.
fn respond_in(
    w: &mut TcpStream,
    status: u16,
    body: Option<&Value>,
    close: bool,
    session: Option<&str>,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Service Unavailable",
    };
    let text = body.map(Value::to_string).unwrap_or_default();
    let mut head = format!("HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\n", text.len());
    if body.is_some() {
        head.push_str("Content-Type: application/json\r\n");
    }
    if let Some(session) = session {
        head.push_str(&format!("Mcp-Session-Id: {session}\r\n"));
    }
    if status == 405 {
        head.push_str("Allow: POST\r\n");
    }
    if close {
        head.push_str("Connection: close\r\n");
    }
    head.push_str("\r\n");
    w.write_all(head.as_bytes())?;
    w.write_all(text.as_bytes())?;
    w.flush()
}

/// A minimal MCP client over Streamable HTTP, for the link and for tests and scripts.
#[cfg(not(target_arch = "wasm32"))]
pub struct HttpClient {
    url: String,
    http: reqwest::blocking::Client,
    session: std::cell::RefCell<Option<String>>,
    next_id: u64,
}

/// The open app's tools for a program that starts its own servers and speaks to them on
/// stdin and stdout, as Claude Desktop does. It says what the tools are by itself, so the
/// program can start before the app does, and passes each call on to the app.
#[cfg(not(target_arch = "wasm32"))]
pub struct Link {
    url: String,
    name: String,
    tools: Vec<crate::tools::ToolSpec>,
    app: Option<HttpClient>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Link {
    /// A link from the program called `name` to the app at `url`, which has `tools`. While
    /// it lasts, the app shows the program as connected.
    pub fn new(url: &str, name: &str, tools: Vec<crate::tools::ToolSpec>) -> Self {
        let (at, by) = (url.to_owned(), name.to_owned());
        let _ = std::thread::Builder::new().name("mcp-here".into()).spawn(move || {
            loop {
                if let Ok((app, _)) = HttpClient::connect(&at, &by) {
                    app.stay();
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        });
        Self { url: url.to_owned(), name: name.to_owned(), tools, app: None }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ToolHost for Link {
    fn tools(&self) -> Vec<crate::tools::ToolSpec> {
        self.tools.clone()
    }

    fn call(&mut self, name: &str, input: Value, _: &Caller) -> crate::tools::ToolOutput {
        use crate::tools::ToolOutput;
        // One more try when the app was closed and opened again since the last call.
        for _ in 0..2 {
            if self.app.is_none() {
                self.app = HttpClient::connect(&self.url, &self.name).ok().map(|(app, _)| app);
            }
            let Some(app) = &mut self.app else { break };
            match app.call_tool(name, input.clone()) {
                Ok(result) => {
                    return ToolOutput {
                        content: result["content"][0]["text"].as_str().unwrap_or_default().to_owned(),
                        is_error: result["isError"] == true,
                        image: result["content"]
                            .as_array()
                            .and_then(|parts| parts.iter().find_map(|p| p["data"].as_str()))
                            .map(str::to_owned),
                        ..ToolOutput::json(&Value::Null)
                    };
                }
                Err(e) if e.starts_with(NOT_SENT) => self.app = None,
                Err(e) => return ToolOutput::error(e),
            }
        }
        ToolOutput::error(
            "SolidDraft isn't open, or doesn't let agents in. Ask the user to open it and turn on \
             \"Let agents use the open app\" in Preferences, AI.",
        )
    }
}

/// How an error starts when a request never reached the app, so it is safe to send again.
#[cfg(not(target_arch = "wasm32"))]
const NOT_SENT: &str = "not sent: ";

#[cfg(not(target_arch = "wasm32"))]
impl HttpClient {
    /// Connects and runs the `initialize` handshake as `client_name`.
    pub fn connect(url: &str, client_name: &str) -> Result<(Self, Value), String> {
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(120))
            .no_proxy()
            .build()
            .map_err(|e| e.to_string())?;
        let mut c = Self { url: url.into(), http, session: Default::default(), next_id: 0 };
        let init = c.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSIONS[0],
                "capabilities": {},
                "clientInfo": { "name": client_name, "version": "1" }
            }),
        )?;
        c.post(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))?;
        Ok((c, init))
    }

    /// Sends a request and returns its result, or the JSON-RPC error as text.
    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let reply = self
            .post(&json!({ "jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params }))?
            .ok_or("no reply")?;
        match reply.get("error") {
            Some(e) => Err(e["message"].as_str().unwrap_or("error").to_owned()),
            None => Ok(reply["result"].clone()),
        }
    }

    /// Holds the event stream until the server closes it.
    pub fn stay(&self) {
        let Some(session) = self.session.borrow().clone() else { return };
        let day = Duration::from_secs(24 * 60 * 60);
        let request =
            self.http.get(&self.url).timeout(day).header(SESSION, session).header("accept", "text/event-stream");
        if let Ok(mut stream) = request.send() {
            let _ = std::io::copy(&mut stream, &mut std::io::sink());
        }
    }

    /// Calls a tool and returns its result: `content`, `isError` and `structuredContent`.
    pub fn call_tool(&mut self, name: &str, arguments: Value) -> Result<Value, String> {
        self.request("tools/call", json!({ "name": name, "arguments": arguments }))
    }

    fn post(&self, body: &Value) -> Result<Option<Value>, String> {
        let mut request = self.http.post(&self.url);
        if let Some(session) = &*self.session.borrow() {
            request = request.header(SESSION, session);
        }
        let resp = request
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", PROTOCOL_VERSIONS[0])
            .body(body.to_string())
            .send()
            .map_err(|e| if e.is_connect() { format!("{NOT_SENT}{e}") } else { e.to_string() })?;
        if let Some(session) = resp.headers().get(SESSION).and_then(|v| v.to_str().ok()) {
            *self.session.borrow_mut() = Some(session.to_owned());
        }
        match resp.status().as_u16() {
            202 => Ok(None),
            200 => {
                let text = resp.text().map_err(|e| e.to_string())?;
                serde_json::from_str(&text).map(Some).map_err(|e| e.to_string())
            }
            s => Err(format!("HTTP {s}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::schema::*;
    use crate::tools::{ToolOutput, ToolSpec};

    struct Echo {
        callers: Vec<Caller>,
    }

    impl ToolHost for Echo {
        fn tools(&self) -> Vec<ToolSpec> {
            vec![ToolSpec {
                name: "echo".into(),
                description: "Echoes".into(),
                input_schema: object(&[("text", string("t"))]),
            }]
        }

        fn call(&mut self, _: &str, input: Value, caller: &Caller) -> ToolOutput {
            self.callers.push(caller.clone());
            ToolOutput::json(&json!({ "echo": input["text"] }))
        }
    }

    #[test]
    fn stdio_handshake_list_and_call() {
        let mut host = Echo { callers: vec![] };
        let mut session = McpSession::new("soliddraft", "0.1.0", "CAD");
        let input = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"claude-code","version":"2"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"echo","arguments":{"text":"hi"}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"echo","arguments":{"text":5}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"resources/list"}),
        ]
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
            + "\nnot json\n";
        let mut out = Vec::new();
        serve_lines(&mut session, &mut host, input.as_bytes(), &mut out).unwrap();
        let replies: Vec<Value> =
            String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(replies.len(), 6, "the notification gets no reply");
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(replies[1]["result"]["tools"][0]["name"], "echo");
        assert_eq!(replies[2]["result"]["structuredContent"]["echo"], "hi");
        assert_eq!(replies[2]["result"]["isError"], false);
        assert_eq!(replies[3]["result"]["isError"], true, "schema check failed");
        assert_eq!(replies[4]["error"]["code"], -32601);
        assert_eq!(replies[5]["error"]["code"], -32700);
        assert_eq!(host.callers, vec![Caller::Mcp { client: "claude-code".into() }]);
    }

    #[test]
    fn http_round_trip_through_the_channel() {
        let (server, rx) = HttpServer::start(0, "a-token", None).unwrap();
        let url = server.url();
        assert!(url.ends_with("/mcp/a-token"), "{url}");
        let worker = std::thread::spawn(move || {
            let mut host = Echo { callers: vec![] };
            let mut session = McpSession::new("soliddraft", "0.1.0", "CAD");
            while let Ok(call) = rx.recv_timeout(Duration::from_secs(10)) {
                assert_eq!(call.client.as_deref(), Some("test-agent"), "every message says who sent it");
                let msg = call.message.clone();
                let reply = session.handle(&mut host, msg);
                call.respond(reply);
                if host.callers.len() == 1 {
                    break;
                }
            }
            host.callers
        });
        let (mut client, init) = HttpClient::connect(&url, "test-agent").unwrap();
        assert_eq!(init["serverInfo"]["name"], "soliddraft");
        let out = client.call_tool("echo", json!({"text": "over http"})).unwrap();
        assert_eq!(out["structuredContent"]["echo"], "over http");
        assert_eq!(worker.join().unwrap(), vec![Caller::Mcp { client: "test-agent".into() }]);

        // The light: on while the client holds its stream, off soon after it goes.
        let settled = |streams: usize| {
            (0..200).any(|_| {
                std::thread::sleep(Duration::from_millis(20));
                server.clients().first().is_some_and(|c| c.streams == streams && c.is_here() == (streams > 0))
            })
        };
        let (addr, session) = (server.addr(), client.session.borrow().clone().unwrap());
        let mut stream = TcpStream::connect(addr).unwrap();
        write!(stream, "GET /mcp/a-token HTTP/1.1\r\nHost: localhost\r\nMcp-Session-Id: {session}\r\n\r\n").unwrap();
        assert!(settled(1), "{:?}", server.clients());
        drop(stream);
        assert!(settled(0), "{:?}", server.clients());
        assert_eq!(server.clients().len(), 1);
        // A client that stays open while the app restarts is known by its session id.
        let restarted = Clients::default();
        assert_eq!(restarted.heard(&session).as_deref(), Some("test-agent"));

        // A page from another site may not drive the app.
        let resp = reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(&url)
            .header("origin", "https://evil.example")
            .body("{}")
            .send()
            .unwrap();
        assert_eq!(resp.status().as_u16(), 403);
        assert!(
            local_origin("http://localhost:3000")
                && local_origin("http://127.0.0.1")
                && !local_origin("http://localhost.evil.example")
        );
    }

    /// Any program on the computer can find the port. Without the token it is told so, whatever
    /// it asks, and nothing it sends reaches the app.
    #[test]
    fn a_client_without_the_token_gets_nowhere() {
        let (server, calls) = HttpServer::start(0, "a-token", None).unwrap();
        let at = format!("http://{}", server.addr());
        let http = reqwest::blocking::Client::builder().no_proxy().build().unwrap();
        let hello =
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"cursor-vscode"}}});
        for path in ["/mcp", "/mcp/", "/mcp/another-one", "/mcp/a-toke", "/mcp?token=a-token"] {
            let answer = http.post(format!("{at}{path}")).body(hello.to_string()).send().unwrap();
            assert_eq!(answer.status().as_u16(), 403, "{path}");
            assert!(answer.text().unwrap().contains("Copy the line"), "{path}");
        }
        let call = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"echo"}});
        for request in [
            http.post(format!("{at}/mcp")).body(call.to_string()).header("authorization", "Bearer wrong"),
            http.post(format!("{at}/mcp")).body(call.to_string()).header(SESSION, "claude-code.1234"),
            http.get(format!("{at}/mcp")).header(SESSION, "claude-code.1234"),
            http.delete(format!("{at}/mcp")).header(SESSION, "claude-code.1234"),
        ] {
            assert_eq!(request.send().unwrap().status().as_u16(), 403);
        }
        assert!(calls.try_recv().is_err() && server.clients().is_empty());
        let mut away: Vec<String> = server.turned_away().into_iter().map(|(name, _)| name).collect();
        away.sort_unstable();
        assert_eq!(away, ["agent", "claude-code", "cursor-vscode"]);

        // The token may also come as a header, for a client that keeps secrets out of addresses.
        let asked = http.post(format!("{at}/mcp")).body(call.to_string()).header("authorization", "Bearer a-token");
        let answered = std::thread::spawn(move || asked.send().unwrap().status().as_u16());
        calls.recv_timeout(Duration::from_secs(10)).unwrap().respond(None);
        assert_eq!(answered.join().unwrap(), 202);
    }
}
