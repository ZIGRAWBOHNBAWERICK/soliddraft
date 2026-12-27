//! Letting the agents a person already has use the open app: what each one needs to be told,
//! and which of them is here now.

use crate::state::AppState;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::time::Duration;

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
    text: fn() -> Copied,
}

/// What an agent is told.
enum Copied {
    /// A line to run once.
    Line(String),
    /// An entry for the agent's own file of servers.
    Entry(serde_json::Value),
}

static ASKED: AtomicU16 = AtomicU16::new(PORT);

/// Says where the app answers agents, so what the page copies leads there.
pub fn use_port(port: u16) {
    ASKED.store(port, Ordering::Relaxed);
}

fn port() -> u16 {
    ASKED.load(Ordering::Relaxed)
}

fn address() -> String {
    soliddraft_assistant::mcp::address(port(), &token())
}

static KEPT: AtomicBool = AtomicBool::new(false);

/// Uses the token of this installation. A program that lets agents in calls it when it starts;
/// a test does not, and leaves nothing on the computer.
pub fn keep_token() {
    KEPT.store(true, Ordering::Relaxed);
}

/// The end of the address an agent is given, which no other program on the computer knows. It
/// is made once for each installation, or for this process when it does not [`keep_token`].
pub fn token() -> String {
    static TOKEN: OnceLock<String> = OnceLock::new();
    let kept = || {
        if !KEPT.load(Ordering::Relaxed) {
            return new_token();
        }
        let folder = crate::file::config_dir().ok_or_else(|| std::io::Error::other("no settings folder"));
        folder.and_then(|folder| kept_token(&folder)).unwrap_or_else(|why| {
            log::warn!("the agents' key lasts until the app closes: {why}");
            new_token()
        })
    };
    TOKEN.get_or_init(kept).clone()
}

fn new_token() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// The token kept in `folder`, in a file that only this person's account may read.
fn kept_token(folder: &Path) -> std::io::Result<String> {
    use std::io::Write;
    let file = folder.join("agent-key");
    let good = |text: &str| text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit());
    if let Ok(text) = std::fs::read_to_string(&file)
        && good(text.trim())
    {
        return Ok(text.trim().to_owned());
    }
    std::fs::create_dir_all(folder)?;
    let token = new_token();
    // Written whole beside it first, so another window never reads half of one.
    let whole = folder.join(format!("agent-key-{}", &token[..8]));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&whole)?.write_all(token.as_bytes())?;
    std::fs::rename(&whole, &file)?;
    Ok(token)
}

/// The agents the page lists.
pub const AGENTS: [Agent; 6] = [
    Agent {
        name: "Claude Code",
        how: "Run it once in a terminal",
        says: &["claude-code"],
        text: || Copied::Line(format!("claude mcp add --scope user --transport http soliddraft {}", address())),
    },
    Agent {
        name: "Codex",
        how: "Run it once in a terminal",
        says: &["codex"],
        text: || Copied::Line(format!("codex mcp add soliddraft --url {}", address())),
    },
    Agent {
        name: "Gemini CLI",
        how: "Run it once in a terminal",
        says: &["gemini"],
        text: || Copied::Line(format!("gemini mcp add --scope user --transport http soliddraft {}", address())),
    },
    Agent {
        name: "OpenCode",
        how: "Run it once in a terminal",
        says: &["opencode"],
        text: || Copied::Line(format!("opencode mcp add soliddraft --global --url {}", address())),
    },
    Agent {
        name: "Cursor",
        how: "In .cursor/mcp.json in your home folder, paste it inside \"mcpServers\". Put a comma between servers",
        says: &["cursor"],
        text: || Copied::Entry(serde_json::json!({ "url": address() })),
    },
    // Claude Desktop starts its servers itself, so the app doubles as one that passes on.
    Agent {
        name: "Claude Desktop",
        how: "In Settings, Developer, Edit Config, paste it inside \"mcpServers\". Put a comma between servers",
        says: &["claude"],
        text: || {
            let mut args = vec![LINK_FLAG.to_owned()];
            if port() != PORT {
                args.extend([LINKED.to_owned(), port().to_string()]);
            }
            Copied::Entry(serde_json::json!({ "command": program(), "args": args }))
        },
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
    /// What the button copies: a line to run, or the entry to add to the servers a file has.
    pub fn text(&self) -> String {
        match (self.text)() {
            Copied::Line(line) => line,
            Copied::Entry(entry) => format!("\"soliddraft\": {}", pretty(&entry)),
        }
    }

    /// The whole file, for someone who has no servers in it yet.
    pub fn whole_file(&self) -> Option<String> {
        match (self.text)() {
            Copied::Line(_) => None,
            Copied::Entry(entry) => Some(pretty(&serde_json::json!({ "mcpServers": { "soliddraft": entry } }))),
        }
    }
}

fn pretty(value: &serde_json::Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

/// How an agent on the page stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    Off,
    On,
    /// It was here, this many minutes ago.
    Left(u64),
    /// It came, but its address lacks the token, as one copied from an earlier version does.
    TurnedAway,
}

/// The agents that have used the app since it opened: the page's own, then the names of any
/// others that are here now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lights {
    pub agents: [Light; AGENTS.len()],
    pub others: Vec<String>,
    /// Others that came without the token.
    pub turned_away: Vec<String>,
}

impl Default for Lights {
    fn default() -> Self {
        Self { agents: [Light::Off; AGENTS.len()], others: Vec::new(), turned_away: Vec::new() }
    }
}

impl AppState {
    /// Which agents are here.
    pub fn agent_lights(&self) -> Lights {
        let mut lights = Lights::default();
        let Some(server) = self.chat.mcp.as_ref().map(|m| &m.server) else { return lights };
        let listed = |name: &str| {
            let name = name.to_lowercase();
            AGENTS.iter().position(|a| a.says.iter().any(|s| name.starts_with(s)))
        };
        for client in server.clients() {
            let here = client.is_here();
            match listed(&client.name) {
                // The clients come with the last heard from first.
                Some(at) if lights.agents[at] == Light::Off => {
                    let minutes = client.last.elapsed().as_secs() / 60;
                    lights.agents[at] = if here { Light::On } else { Light::Left(minutes.max(1)) };
                }
                None if here && !lights.others.contains(&client.name) => lights.others.push(client.name),
                _ => {}
            }
        }
        for (name, at) in server.turned_away() {
            match listed(&name) {
                _ if at.elapsed() > Duration::from_secs(10 * 60) => {}
                Some(at) if lights.agents[at] == Light::On => {}
                Some(at) => lights.agents[at] = Light::TurnedAway,
                None => lights.turned_away.push(name),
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
    if let Some(port) = std::env::args().nth(3).and_then(|port| port.parse().ok()) {
        use_port(port);
    }
    let tools = crate::command_tools::tool_specs(crate::command_tools::Surface::Mcp);
    let mut session = McpSession::new("soliddraft", env!("CARGO_PKG_VERSION"), crate::command_tools::MCP_INSTRUCTIONS);
    let ended = serve_stdio(&mut session, &mut Link::new(&address(), &name, tools));
    std::process::exit(i32::from(ended.is_err()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_is_made_once_and_only_this_account_reads_it() {
        let folder = std::env::temp_dir().join(format!("soliddraft-agent-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let token = kept_token(&folder).unwrap();
        assert_eq!(kept_token(&folder).unwrap(), token, "it is the same the next time");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(folder.join("agent-key")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "nothing else is left there");
        // A file that is not a token is replaced.
        std::fs::write(folder.join("agent-key"), "").unwrap();
        let again = kept_token(&folder).unwrap();
        assert!(again.len() == 32 && again != token);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_file_with_other_servers_gets_an_entry_and_not_a_whole_file() {
        for agent in &AGENTS {
            let Some(whole) = agent.whole_file() else {
                assert!(agent.text().contains(&token()) && !agent.text().contains('\n'), "{}", agent.name);
                continue;
            };
            // The entry beside another server, as a person puts it there.
            let mine = format!("{{\"mcpServers\": {{\"other\": {{\"url\": \"x\"}}, {}}}}}", agent.text());
            let mine: serde_json::Value = serde_json::from_str(&mine).unwrap();
            let whole: serde_json::Value = serde_json::from_str(&whole).unwrap();
            assert_eq!(mine["mcpServers"]["soliddraft"], whole["mcpServers"]["soliddraft"], "{}", agent.name);
            assert_eq!(mine["mcpServers"]["other"]["url"], "x");
        }
    }
}
