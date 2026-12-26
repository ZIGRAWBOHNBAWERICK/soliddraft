//! Letting the agents a person already has use the open app: what each one needs to be told,
//! and which of them is here now.

use crate::state::AppState;
use std::sync::atomic::{AtomicU16, Ordering};

/// Where the open app answers agents, unless a port was asked for.
pub const PORT: u16 = 47811;

/// How the app is started to link a program that starts its own servers (see `main.rs`).
pub const LINK_FLAG: &str = "--agent-link";

/// An agent, and how it is told about the app. Each was checked against the tool's own
/// documentation or program on 26 December 2026.
pub struct Agent {
    pub name: &'static str,
    /// What to do with what the button copies.
    pub how: &'static str,
    /// How the names it gives itself start.
    says: &'static [&'static str],
    text: fn() -> String,
}

static ASKED: AtomicU16 = AtomicU16::new(PORT);

/// Answers agents at another port, for tests that share a machine.
#[doc(hidden)]
pub fn use_port(port: u16) {
    ASKED.store(port, Ordering::Relaxed);
}

fn port() -> u16 {
    ASKED.load(Ordering::Relaxed)
}

fn address() -> String {
    format!("http://127.0.0.1:{}/mcp", port())
}

fn servers(entry: serde_json::Value) -> String {
    let all = serde_json::json!({ "mcpServers": { "soliddraft": entry } });
    serde_json::to_string_pretty(&all).unwrap_or_default()
}

/// The agents the page lists.
pub const AGENTS: [Agent; 6] = [
    Agent {
        name: "Claude Code",
        how: "Run it once in a terminal",
        says: &["claude-code"],
        text: || format!("claude mcp add --scope user --transport http soliddraft {}", address()),
    },
    Agent {
        name: "Codex",
        how: "Run it once in a terminal",
        says: &["codex"],
        text: || format!("codex mcp add soliddraft --url {}", address()),
    },
    Agent {
        name: "Gemini CLI",
        how: "Run it once in a terminal",
        says: &["gemini"],
        text: || format!("gemini mcp add --scope user --transport http soliddraft {}", address()),
    },
    Agent {
        name: "OpenCode",
        how: "Run it once in a terminal",
        says: &["opencode"],
        text: || format!("opencode mcp add soliddraft --global --url {}", address()),
    },
    Agent {
        name: "Cursor",
        how: "Paste it in the file .cursor/mcp.json in your home folder",
        says: &["cursor"],
        text: || servers(serde_json::json!({ "url": address() })),
    },
    // Claude Desktop starts its servers itself, so the app doubles as one that passes on.
    Agent {
        name: "Claude Desktop",
        how: "Paste it in Settings, Developer, Edit Config, then restart Claude",
        says: &["claude"],
        text: || servers(serde_json::json!({ "command": program(), "args": [LINK_FLAG] })),
    },
];

/// The name the link gives for Claude Desktop.
pub const LINKED: &str = "claude-desktop";

/// This program, as another one starts it.
fn program() -> String {
    // An AppImage runs from a folder that is gone when it closes; the file itself stays.
    let image = std::env::var_os("APPIMAGE").map(std::path::PathBuf::from);
    let program = image.or_else(|| std::env::current_exe().ok());
    program.map_or_else(|| "soliddraft-app".into(), |p| p.display().to_string())
}

impl Agent {
    /// What the button copies.
    pub fn text(&self) -> String {
        (self.text)()
    }
}

/// How an agent on the page stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    Off,
    On,
    /// It was here, this many minutes ago.
    Left(u64),
}

/// The agents that have used the app since it opened: the page's own, then the names of any
/// others that are here now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lights {
    pub agents: [Light; AGENTS.len()],
    pub others: Vec<String>,
}

impl Default for Lights {
    fn default() -> Self {
        Self { agents: [Light::Off; AGENTS.len()], others: Vec::new() }
    }
}

impl AppState {
    /// Which agents are here.
    pub fn agent_lights(&self) -> Lights {
        let mut lights = Lights::default();
        let clients = self.chat.mcp.as_ref().map(|m| m.server.clients()).unwrap_or_default();
        for client in clients {
            let name = client.name.to_lowercase();
            let here = client.is_here();
            match AGENTS.iter().position(|a| a.says.iter().any(|s| name.starts_with(s))) {
                // The clients come with the last heard from first.
                Some(at) if lights.agents[at] == Light::Off => {
                    let minutes = client.last.elapsed().as_secs() / 60;
                    lights.agents[at] = if here { Light::On } else { Light::Left(minutes.max(1)) };
                }
                None if here && !lights.others.contains(&client.name) => lights.others.push(client.name),
                _ => {}
            }
        }
        lights
    }

    /// Lets agents in, or stops.
    pub(super) fn let_agents(&mut self, on: bool) {
        self.ai.agents_trouble = None;
        if !on {
            self.chat.mcp = None;
        } else if self.chat.mcp.is_none()
            && let Err(why) = self.start_mcp(port(), self.chat.waker())
        {
            log::warn!("{why}");
            self.ai.agents_trouble = Some(
                "Agents are already using another SolidDraft window. Close that one, then turn this on again.".into(),
            );
        }
    }

    /// Lets agents in when the person said so before.
    pub fn agents_at_start(&mut self) {
        if self.ai.settings.agents {
            self.let_agents(true);
        }
    }
}

/// Runs this program as the link between the open app and a program that starts its own
/// servers, when it was started for that. It then ends without opening a window.
#[cfg(not(target_arch = "wasm32"))]
pub fn link_when_asked() {
    if std::env::args().nth(1).as_deref() != Some(LINK_FLAG) {
        return;
    }
    use soliddraft_assistant::mcp::{Link, McpSession, serve_stdio};
    let name = std::env::args().nth(2).unwrap_or_else(|| LINKED.to_owned());
    let tools = crate::command_tools::tool_specs(crate::command_tools::Surface::Mcp);
    let mut session = McpSession::new("soliddraft", env!("CARGO_PKG_VERSION"), crate::command_tools::MCP_INSTRUCTIONS);
    let ended = serve_stdio(&mut session, &mut Link::new(&address(), &name, tools));
    std::process::exit(i32::from(ended.is_err()));
}
