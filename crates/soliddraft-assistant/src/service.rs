//! The services the assistant can use: what each is called, where it answers, where its keys
//! come from, how its models are listed, and which of them is a good first choice.

use crate::formats::Api;
use crate::http::HttpRequest;
use crate::key::ApiKey;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Mutex;

/// The services the assistant can talk to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    /// Claude, on the Anthropic API.
    Anthropic,
    /// ChatGPT's models, on the OpenAI API.
    OpenAi,
    /// Gemini, on the Gemini API.
    Gemini,
    /// OpenCode: its Go plan, and Zen for pay as you go.
    OpenCode,
    /// OpenRouter.
    OpenRouter,
    /// Any address that answers as OpenAI's chat completions do, on the internet or on this
    /// computer.
    Other,
    /// The AI a site's owner provides with the browser version, on the site's own key.
    Site,
}

impl ProviderKind {
    /// Every service a person can connect, in the order the settings list them.
    pub const ALL: [ProviderKind; 6] = [
        ProviderKind::Anthropic,
        ProviderKind::OpenAi,
        ProviderKind::Gemini,
        ProviderKind::OpenCode,
        ProviderKind::OpenRouter,
        ProviderKind::Other,
    ];

    /// The order an unset choice tries the services with a key in.
    pub(crate) const AUTOMATIC: [ProviderKind; 6] = [
        ProviderKind::Anthropic,
        ProviderKind::OpenRouter,
        ProviderKind::OpenAi,
        ProviderKind::Gemini,
        ProviderKind::OpenCode,
        ProviderKind::Other,
    ];

    /// The id used in settings, on the command line and in `SOLIDDRAFT_PROVIDER`.
    pub fn id(self) -> &'static str {
        match self {
            ProviderKind::Anthropic => "anthropic",
            ProviderKind::OpenAi => "openai",
            ProviderKind::Gemini => "gemini",
            ProviderKind::OpenCode => "opencode",
            ProviderKind::OpenRouter => "openrouter",
            ProviderKind::Other => "other",
            ProviderKind::Site => "site",
        }
    }

    /// The name people know the service by.
    pub fn label(self) -> &'static str {
        match self {
            ProviderKind::Anthropic => "Claude",
            ProviderKind::OpenAi => "ChatGPT",
            ProviderKind::Gemini => "Gemini",
            ProviderKind::OpenCode => "OpenCode",
            ProviderKind::OpenRouter => "OpenRouter",
            ProviderKind::Other => "Other",
            ProviderKind::Site => "This site's AI",
        }
    }

    /// Reads an id or a name, ignoring case.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let is = |k: &ProviderKind| k.id().eq_ignore_ascii_case(text) || k.label().eq_ignore_ascii_case(text);
        Self::ALL.into_iter().find(is)
    }

    /// The environment variable that holds this service's key.
    pub fn key_var(self) -> &'static str {
        match self {
            ProviderKind::Anthropic => "ANTHROPIC_API_KEY",
            ProviderKind::OpenAi => "OPENAI_API_KEY",
            ProviderKind::Gemini => "GEMINI_API_KEY",
            ProviderKind::OpenCode => "OPENCODE_API_KEY",
            ProviderKind::OpenRouter => "OPENROUTER_API_KEY",
            ProviderKind::Other | ProviderKind::Site => "SOLIDDRAFT_OTHER_API_KEY",
        }
    }

    /// The page where the service gives out keys.
    pub fn key_page(self) -> Option<&'static str> {
        match self {
            ProviderKind::Anthropic => Some("https://platform.claude.com/settings/keys"),
            ProviderKind::OpenAi => Some("https://platform.openai.com/api-keys"),
            ProviderKind::Gemini => Some("https://aistudio.google.com/apikey"),
            ProviderKind::OpenCode => Some("https://opencode.ai/console"),
            ProviderKind::OpenRouter => Some("https://openrouter.ai/keys"),
            ProviderKind::Other | ProviderKind::Site => None,
        }
    }

    /// The page where credit is added.
    pub fn credit_page(self) -> Option<&'static str> {
        match self {
            ProviderKind::Anthropic => Some("https://platform.claude.com/settings/billing"),
            ProviderKind::OpenAi => Some("https://platform.openai.com/settings/organization/billing"),
            ProviderKind::Gemini => Some("https://aistudio.google.com/billing"),
            ProviderKind::OpenCode => Some("https://opencode.ai/console"),
            ProviderKind::OpenRouter => Some("https://openrouter.ai/settings/credits"),
            ProviderKind::Other | ProviderKind::Site => None,
        }
    }

    /// Why the service cannot be used from a web page. OpenCode answers no browser's
    /// preflight on its model addresses (checked 26 December 2026), so the page's request
    /// never leaves the browser.
    pub fn desktop_only(self) -> bool {
        self == ProviderKind::OpenCode
    }

    /// The model used when no setting names one and the service's list was not read yet.
    pub fn default_model(self) -> Model {
        match self {
            ProviderKind::Anthropic => Model::known(self, crate::DEFAULT_MODEL),
            ProviderKind::OpenAi => Model::known(self, "gpt-6.3-astra"),
            ProviderKind::Gemini => Model::known(self, "gemini-helium"),
            ProviderKind::OpenCode => Model::known(self, "opencode-go/kimi-k3"),
            ProviderKind::OpenRouter => Model::known(self, crate::OPENROUTER_DEFAULT_MODEL),
            ProviderKind::Other | ProviderKind::Site => Model::known(self, ""),
        }
    }

    /// The models to start on, best first. One ending in `*` stands for the newest model
    /// whose id fits, so a good choice stays good as the service moves on.
    fn first_choices(self) -> &'static [&'static str] {
        match self {
            ProviderKind::Anthropic => &["claude-opus-*", "claude-sonnet-*"],
            ProviderKind::OpenAi => &["gpt-*-astra", "gpt-*-sol", "gpt-*"],
            ProviderKind::Gemini => &["gemini-helium", "gemini-*-neon", "gemini-*-flash", "gemini-*"],
            ProviderKind::OpenCode => {
                &["opencode-go/kimi-*", "opencode-go/glm-*", "opencode/claude-opus-*", "opencode/gpt-*"]
            }
            ProviderKind::OpenRouter => &["anthropic/claude-opus-*", "anthropic/claude-*"],
            ProviderKind::Other | ProviderKind::Site => &[],
        }
    }

    /// The address the environment gives for a service in place of its own. It goes only with
    /// the key the environment gives: a key typed on the service's card goes to the service.
    pub(crate) fn environment_address(self) -> String {
        let var = match self {
            ProviderKind::Anthropic => "ANTHROPIC_BASE_URL",
            ProviderKind::OpenAi => "OPENAI_BASE_URL",
            ProviderKind::OpenRouter => "OPENROUTER_BASE_URL",
            _ => return String::new(),
        };
        std::env::var(var).unwrap_or_default().trim().to_owned()
    }

    /// The address before the format's path, for one format. `address` is where
    /// [`ProviderKind::Other`] answers, or stands in for the service's own when it is not empty.
    pub(crate) fn base(self, api: Api, go: bool, address: &str) -> String {
        if let Some(base) = SENT_TO.lock().unwrap_or_else(|e| e.into_inner()).as_deref() {
            return format!("{base}/{}", self.id());
        }
        let address = address.trim().trim_end_matches('/');
        let or = |usual: &str| if address.is_empty() { usual.to_owned() } else { address.to_owned() };
        match self {
            ProviderKind::Anthropic => or(ANTHROPIC) + "/v1",
            ProviderKind::OpenAi => or("https://api.openai.com/v1"),
            ProviderKind::Gemini => "https://generativelanguage.googleapis.com/v1beta".into(),
            ProviderKind::OpenCode => {
                let family = match api {
                    Api::Messages => "anthropic/v1",
                    Api::Responses | Api::Chat => "openai/v1",
                    Api::Interactions => "google/v1beta",
                };
                format!("https://opencode.ai/inference/{}{family}", if go { "go/" } else { "" })
            }
            ProviderKind::OpenRouter => or("https://openrouter.ai/api") + "/v1",
            ProviderKind::Other => address.to_owned(),
            ProviderKind::Site => String::new(),
        }
    }

    /// Adds the key the way the service takes it.
    pub(crate) fn sign(self, request: &mut HttpRequest, key: Option<&ApiKey>) {
        if self == ProviderKind::Anthropic {
            request.headers.push(("anthropic-version", "2023-06-01".into()));
            // Anthropic answers a web page only when the page says it means to.
            if cfg!(target_arch = "wasm32") {
                request.headers.push(("anthropic-dangerous-direct-browser-access", "true".into()));
            }
        }
        request.key = key.cloned().map(|key| match self {
            ProviderKind::Anthropic => ("x-api-key", "", key),
            ProviderKind::Gemini => ("x-goog-api-key", "", key),
            _ => ("authorization", "Bearer ", key),
        });
    }

    /// The request that lists the models. Every service but OpenRouter refuses it with a
    /// wrong key, and it costs nothing.
    pub(crate) fn list_request(self, key: Option<&ApiKey>, address: &str, go: bool) -> HttpRequest {
        let sent = SENT_TO.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        let base = match self {
            ProviderKind::OpenCode if !sent => {
                format!("https://opencode.ai/inference{}/v1", if go { "/go" } else { "" })
            }
            ProviderKind::OpenCode if go => self.base(Api::Chat, go, address) + "/go",
            _ => self.base(Api::Chat, go, address),
        };
        let query = match self {
            ProviderKind::Anthropic => "?limit=1000",
            ProviderKind::Gemini => "?pageSize=1000",
            ProviderKind::OpenRouter => "?supported_parameters=tools",
            _ => "",
        };
        let mut request = HttpRequest::get(format!("{base}/models{query}"));
        self.sign(&mut request, key);
        request
    }

    /// The free request that says whether a key is good, for a service whose model list
    /// does not. For OpenCode it says whether the key has the Go plan.
    pub(crate) fn key_request(self, key: &ApiKey, address: &str) -> Option<HttpRequest> {
        let sent = SENT_TO.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        let url = match self {
            ProviderKind::OpenRouter => self.base(Api::Chat, false, address) + "/key",
            ProviderKind::OpenCode if sent => self.base(Api::Chat, false, "") + "/usage",
            ProviderKind::OpenCode => "https://opencode.ai/inference/go/v1/usage".into(),
            _ => return None,
        };
        let mut request = HttpRequest::get(url);
        self.sign(&mut request, Some(key));
        Some(request)
    }

    /// The models in the service's list that can hold a conversation and use tools, newest
    /// first.
    pub(crate) fn read_models(self, list: &Value, go: bool) -> Vec<Model> {
        let rows = list["data"].as_array().or_else(|| list["models"].as_array());
        let mut models: Vec<Model> = rows.into_iter().flatten().filter_map(|row| self.read_model(row, go)).collect();
        if self != ProviderKind::Other {
            models.sort_by_key(|m| std::cmp::Reverse(m.created));
        }
        models
    }

    fn read_model(self, row: &Value, go: bool) -> Option<Model> {
        let id = row["id"].as_str().or_else(|| row["name"].as_str())?;
        let has = |v: &Value, what: &str| v.as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some(what)));
        let mut model = Model::known(self, id);
        model.created = row["created"].as_i64().unwrap_or_default();
        match self {
            ProviderKind::Anthropic => {
                model.name = row["display_name"].as_str().unwrap_or(id).to_owned();
                model.created = day(row["created_at"].as_str().unwrap_or_default());
                model.output = row["max_tokens"].as_u64().filter(|n| *n > 0);
                if let Some(effort) = row["capabilities"]["effort"]["supported"].as_bool() {
                    model.effort = effort;
                }
            }
            ProviderKind::OpenAi => {
                const OTHER_WORK: [&str; 11] = [
                    "audio",
                    "realtime",
                    "live",
                    "image",
                    "transcribe",
                    "tts",
                    "search",
                    "instruct",
                    "cyber",
                    "decision",
                    "embedding",
                ];
                // The assistant needs the tools and thinking that came with GPT-5.
                let version = id.strip_prefix("gpt-")?.split(['.', '-']).next()?.parse::<u32>().ok()?;
                if version < 5 || OTHER_WORK.iter().any(|w| id.contains(w)) || is_dated(id) {
                    return None;
                }
            }
            ProviderKind::Gemini => {
                let id = id.strip_prefix("models/").unwrap_or(id);
                const OTHER_WORK: [&str; 10] = [
                    "tts",
                    "image",
                    "banana",
                    "live",
                    "audio",
                    "embedding",
                    "transcribe",
                    "decision",
                    "robotics",
                    "omni",
                ];
                if !id.starts_with("gemini-")
                    || !has(&row["supportedGenerationMethods"], "generateContent")
                    || OTHER_WORK.iter().any(|w| id.contains(w))
                {
                    return None;
                }
                model.id = id.to_owned();
                model.name = row["displayName"].as_str().unwrap_or(id).to_owned();
                model.output = row["outputTokenLimit"].as_u64();
            }
            ProviderKind::OpenCode => {
                if row["type"] != "chat" || row["capabilities"]["tools"]["supported"] != true {
                    return None;
                }
                // Free models answer only OpenCode's own program.
                if !go && row["cost"]["text"]["input"]["price"].as_f64() == Some(0.0) {
                    return None;
                }
                model.id = format!("{}/{id}", if go { "opencode-go" } else { "opencode" });
                let plan = if go { "Go" } else { "Zen" };
                model.name = format!("{} · {plan}", row["name"].as_str().unwrap_or(id));
                let native = [Api::Messages, Api::Responses].into_iter().find(|a| !row["api"][a.listed_as()].is_null());
                // Every text model also answers as chat completions, which OpenCode translates.
                model.api = native.unwrap_or(Api::Chat);
                model.output = row["limit"]["output"].as_u64();
                model.images = has(&row["modalities"]["input"], "image/png");
            }
            ProviderKind::OpenRouter => {
                if !has(&row["endpoints"], "/api/v1/messages") || !has(&row["supported_parameters"], "tools") {
                    return None;
                }
                model.name = row["name"].as_str().unwrap_or(id).to_owned();
                model.output = row["top_provider"]["max_completion_tokens"].as_u64();
                model.effort = row["reasoning"]["supported_efforts"].is_array();
                model.images = has(&row["architecture"]["input_modalities"], "image");
            }
            ProviderKind::Other => {
                if ["embed", "whisper", "tts", "rerank"].iter().any(|w| id.contains(w)) {
                    return None;
                }
            }
            ProviderKind::Site => return None,
        }
        Some(model)
    }

    /// The model to start on from the service's own list.
    pub fn best_of(self, models: &[Model]) -> Option<&Model> {
        let fits = |id: &str, pattern: &str| match pattern.split_once('*') {
            Some((before, after)) => {
                id.len() >= before.len() + after.len() && id.starts_with(before) && id.ends_with(after)
            }
            None => id == pattern,
        };
        let newest = |pattern: &&str| models.iter().filter(|m| fits(&m.id, pattern)).max_by_key(|m| m.created);
        self.first_choices().iter().find_map(newest).or_else(|| models.first())
    }
}

impl std::fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

pub(crate) const ANTHROPIC: &str = "https://api.anthropic.com";

/// Where every service's requests go instead, for tests against a stand-in.
static SENT_TO: Mutex<Option<String>> = Mutex::new(None);

/// Sends every service's requests to `<base>/<service id>`, for tests; `None` goes back.
#[doc(hidden)]
pub fn send_to(base: Option<String>) {
    *SENT_TO.lock().unwrap_or_else(|e| e.into_inner()) = base;
}

/// A model, with what the service's list says about using it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    /// The id requests carry. OpenCode's say the plan first: `opencode-go/kimi-k3`.
    pub id: String,
    /// The name people know it by.
    pub name: String,
    /// The format it is spoken to in.
    pub api: Api,
    /// The most tokens a reply may have, when the list says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    /// Whether it takes how hard to think.
    #[serde(default)]
    pub effort: bool,
    /// Whether it can be shown pictures.
    #[serde(default)]
    pub images: bool,
    /// When it came out, in seconds or any count that grows.
    #[serde(default, skip)]
    pub created: i64,
}

impl Model {
    /// A model known only by its id, as typed or as saved before the list was read. It is taken
    /// to see pictures only when every model of its family does: one that cannot would refuse
    /// the whole request.
    pub fn known(kind: ProviderKind, id: &str) -> Self {
        let api = match kind {
            ProviderKind::Anthropic | ProviderKind::OpenRouter => Api::Messages,
            ProviderKind::OpenAi => Api::Responses,
            ProviderKind::Gemini => Api::Interactions,
            ProviderKind::OpenCode | ProviderKind::Other | ProviderKind::Site => Api::Chat,
        };
        let other = kind == ProviderKind::Other;
        let sees = match kind {
            ProviderKind::Anthropic | ProviderKind::OpenAi | ProviderKind::Gemini | ProviderKind::Site => true,
            ProviderKind::OpenCode | ProviderKind::OpenRouter => {
                ["claude", "gpt-", "gemini"].iter().any(|family| id.contains(family)) && !id.contains("gpt-oss")
            }
            ProviderKind::Other => false,
        };
        let model = Self {
            id: id.to_owned(),
            name: id.to_owned(),
            api,
            output: None,
            effort: !other,
            images: sees,
            created: 0,
        };
        Self { effort: model.effort && !model.is_early_claude(), ..model }
    }

    /// Whether it is a Claude model, which takes the settings only Claude has.
    pub fn is_claude(&self) -> bool {
        self.id.contains("claude")
    }

    /// The Claude generation, such as 5 for `claude-opus-5-5`.
    pub(crate) fn claude_generation(&self) -> Option<u32> {
        self.id.split_once("claude-")?.1.split(['-', '.']).find_map(|part| part.parse().ok())
    }

    fn is_early_claude(&self) -> bool {
        self.claude_generation().is_some_and(|n| n < 5)
    }

    /// Whether it is on OpenCode's Go plan.
    pub(crate) fn is_go(&self) -> bool {
        self.id.starts_with("opencode-go/")
    }

    /// The id as the service takes it.
    pub(crate) fn sent_id(&self) -> &str {
        let plain = self.id.strip_prefix("opencode-go/").or_else(|| self.id.strip_prefix("opencode/"));
        plain.unwrap_or(&self.id)
    }
}

/// Where an address is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// On this computer.
    Here,
    /// On the network this computer is in.
    Near,
    /// Anywhere else.
    Internet,
}

/// The host an address names, as a browser reads it: what goes before an `@` is a login, and
/// a backslash ends the host as a slash does.
pub fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let rest = rest.split(['/', '\\', '?', '#']).next().unwrap_or_default();
    let rest = rest.rsplit('@').next().unwrap_or_default();
    let six = rest.strip_prefix('[').and_then(|r| r.split_once(']')).map(|(host, _)| host);
    six.unwrap_or_else(|| rest.split(':').next().unwrap_or_default()).to_ascii_lowercase()
}

/// Where an address is. One that only looks near counts as the internet.
pub fn place(url: &str) -> Place {
    let host = host(url);
    let four = |ip: Ipv4Addr| match ip.octets() {
        [127, ..] | [0, 0, 0, 0] => Place::Here,
        // The last is the range private networks between offices use.
        [10, ..] | [192, 168, ..] | [169, 254, ..] | [172, 16..=31, ..] | [100, 64..=127, ..] => Place::Near,
        _ => Place::Internet,
    };
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => return four(ip),
        Ok(IpAddr::V6(ip)) => {
            return match (ip.to_ipv4_mapped(), ip.segments()[0]) {
                (Some(ip), _) => four(ip),
                _ if ip.is_loopback() => Place::Here,
                (_, 0xfc00..=0xfdff | 0xfe80..=0xfebf) => Place::Near,
                _ => Place::Internet,
            };
        }
        Err(_) => {}
    }
    let name = host.trim_end_matches('.');
    if name == "localhost" || name.ends_with(".localhost") {
        return Place::Here;
    }
    let plain = name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    // A number with no dots is an address written another way.
    let word = !name.contains('.') && name.contains(|c: char| c.is_ascii_alphabetic()) && !name.starts_with("0x");
    let ends = [".local", ".lan", ".home", ".home.arpa", ".internal", ".localdomain"];
    if plain && (word || ends.iter().any(|end| name.ends_with(end))) { Place::Near } else { Place::Internet }
}

/// Whether an address is on this computer.
pub fn is_local(url: &str) -> bool {
    place(url) == Place::Here
}

/// Where an address is when what goes there could be read on the way, because the address is
/// not encrypted and not on this computer.
pub fn in_the_open(url: &str) -> Option<Place> {
    let encrypted = url.get(..8).is_some_and(|start| start.eq_ignore_ascii_case("https://"));
    Some(place(url)).filter(|place| !encrypted && *place != Place::Here)
}

/// An address as a person types it, ready for use: with `http://` for this computer or
/// `https://` for anywhere else when neither was typed, and without the format's own path.
pub fn tidy_address(typed: &str) -> String {
    let typed = typed.trim().trim_end_matches('/');
    let typed = typed.strip_suffix("/chat/completions").unwrap_or(typed);
    match typed {
        "" => String::new(),
        _ if typed.contains("://") => typed.to_owned(),
        _ if is_local(typed) => format!("http://{typed}"),
        _ => format!("https://{typed}"),
    }
}

/// A service whose keys start in a way no other's do.
pub fn owner_of(key: &str) -> Option<ProviderKind> {
    let key = key.trim();
    [
        ("sk-ant-", ProviderKind::Anthropic),
        ("sk-or-", ProviderKind::OpenRouter),
        ("sk-proj-", ProviderKind::OpenAi),
        ("AIza", ProviderKind::Gemini),
    ]
    .into_iter()
    .find_map(|(start, kind)| key.starts_with(start).then_some(kind))
}

/// Days counted from a date such as `2026-02-19T00:00:00Z`, good for telling which is newer.
fn day(date: &str) -> i64 {
    let digits = date.get(..10).unwrap_or_default().replace('-', "");
    digits.parse().unwrap_or_default()
}

/// Whether an id ends in a date, as a fixed copy of a model does.
fn is_dated(id: &str) -> bool {
    let tail: Vec<&str> = id.rsplitn(4, '-').collect();
    tail.len() == 4
        && tail[..3].iter().rev().map(|p| p.len()).eq([4, 2, 2])
        && tail[..3].iter().all(|p| p.parse::<u32>().is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_list_gives_the_models_that_can_work_and_the_newest_good_one() {
        let openai = json!({"data": [
            {"id": "gpt-6.3-astra", "created": 30}, {"id": "gpt-7-astra", "created": 40}, {"id": "gpt-7-luna", "created": 50},
            {"id": "gpt-7-astra-2027-01-05", "created": 60}, {"id": "gpt-4o", "created": 1}, {"id": "gpt-live-1.1", "created": 70},
            {"id": "text-embedding-3-small", "created": 2}, {"id": "gpt-6-realtime", "created": 80}
        ]});
        let models = ProviderKind::OpenAi.read_models(&openai, false);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["gpt-7-luna", "gpt-7-astra", "gpt-6.3-astra"]);
        assert_eq!(ProviderKind::OpenAi.best_of(&models).unwrap().id, "gpt-7-astra");

        let claude = json!({"data": [
            {"id": "claude-haiku-4-5", "display_name": "Claude Haiku 4.5", "created_at": "2025-10-15T00:00:00Z", "max_tokens": 64000,
             "capabilities": {"effort": {"supported": false}}},
            {"id": "claude-opus-5-5", "display_name": "Claude Opus 5.5", "created_at": "2026-09-01T00:00:00Z", "max_tokens": 128000},
            {"id": "claude-opus-5-6", "display_name": "Claude Opus 5.6", "created_at": "2026-12-21T00:00:00Z", "max_tokens": 128000}
        ]});
        let models = ProviderKind::Anthropic.read_models(&claude, false);
        assert_eq!(ProviderKind::Anthropic.best_of(&models).unwrap().name, "Claude Opus 5.6");
        assert!(!models.last().unwrap().effort && models[0].effort);

        let gemini = json!({"models": [
            {"name": "models/gemini-helium", "displayName": "Gemini Helium", "supportedGenerationMethods": ["generateContent"], "outputTokenLimit": 65536},
            {"name": "models/gemini-3.8-flash-tts", "supportedGenerationMethods": ["generateContent"]},
            {"name": "models/gemini-embedding-2", "supportedGenerationMethods": ["embedContent"]}
        ]});
        let models = ProviderKind::Gemini.read_models(&gemini, false);
        assert_eq!((models.len(), models[0].id.as_str(), models[0].output), (1, "gemini-helium", Some(65536)));
    }

    #[test]
    fn opencode_models_carry_their_plan_and_their_own_format() {
        let row = |id: &str, api: Value, price: f64| {
            json!({"id": id, "name": id, "type": "chat", "created": 1, "capabilities": {"tools": {"supported": true}},
                "api": api, "limit": {"output": 32000}, "modalities": {"input": ["text"]}, "cost": {"text": {"input": {"price": price}}}})
        };
        let list = json!({"data": [
            row("kimi-k3", json!({"chat-completions": {}}), 1.0), row("minimax-m4", json!({"chat-completions": {}, "messages": {}}), 1.0),
            row("gpt-6-luna", json!({"responses": {}}), 1.0), row("gemini-4-argon", json!({"interactions": {}, "generate-content": {}}), 1.0),
            row("flint-free", json!({"chat-completions": {}}), 0.0), json!({"id": "veo-3.1", "type": "video"})
        ]});
        let go = ProviderKind::OpenCode.read_models(&list, true);
        let apis: Vec<Api> = go.iter().map(|m| m.api).collect();
        assert_eq!(apis, [Api::Chat, Api::Messages, Api::Responses, Api::Chat, Api::Chat]);
        assert_eq!((go[0].id.as_str(), go[0].sent_id(), go[0].is_go()), ("opencode-go/kimi-k3", "kimi-k3", true));
        assert_eq!(ProviderKind::OpenCode.read_models(&list, false).len(), 4, "Zen's free models answer only OpenCode");
        assert_eq!(ProviderKind::OpenCode.base(Api::Chat, true, ""), "https://opencode.ai/inference/go/openai/v1");
    }

    #[test]
    fn a_model_known_by_its_id_sees_only_when_its_family_does() {
        let sees = |kind, id| Model::known(kind, id).images;
        assert!(sees(ProviderKind::OpenRouter, "openai/gpt-6.3-astra") && sees(ProviderKind::Anthropic, "claude-x"));
        assert!(
            !sees(ProviderKind::OpenRouter, "deepseek/deepseek-v4") && !sees(ProviderKind::OpenCode, "opencode-go/x")
        );
        assert!(!sees(ProviderKind::OpenRouter, "openai/gpt-oss-120b") && !sees(ProviderKind::Other, "llama"));
    }

    #[test]
    fn addresses_are_taken_as_people_type_them() {
        assert_eq!(tidy_address(" localhost:11434/v1/ "), "http://localhost:11434/v1");
        assert_eq!(tidy_address("llm.example.com/v1/chat/completions"), "https://llm.example.com/v1");
        assert_eq!(tidy_address("http://10.0.0.5:8000/v1"), "http://10.0.0.5:8000/v1");
        assert!(is_local("http://127.0.0.1:1234/v1") && !is_local("https://localhost.evil.example/v1"));
    }

    #[test]
    fn an_address_that_could_be_read_on_the_way_is_known() {
        for (url, open) in [
            ("https://llm.example.com/v1", None),
            ("HTTPS://llm.example.com/v1", None),
            ("http://localhost:11434/v1", None),
            ("http://[::1]:1234/v1", None),
            ("http://127.8.0.1/v1", None),
            ("http://192.168.1.20:8000/v1", Some(Place::Near)),
            ("http://[fd00::12]:8000/v1", Some(Place::Near)),
            ("http://nas:8000/v1", Some(Place::Near)),
            ("http://models.lan/v1", Some(Place::Near)),
            ("http://llm.example.com/v1", Some(Place::Internet)),
            ("HTTP://8.8.8.8/v1", Some(Place::Internet)),
            ("http://134744072/v1", Some(Place::Internet)),
            ("http://0x08080808/v1", Some(Place::Internet)),
            ("http://[2606:4700::1111]/v1", Some(Place::Internet)),
            ("http://localhost@evil.example/v1", Some(Place::Internet)),
            ("http://evil.example\\@localhost/v1", Some(Place::Internet)),
            ("http://evil%2eexample/v1", Some(Place::Internet)),
        ] {
            assert_eq!(in_the_open(url), open, "{url}");
        }
    }

    #[test]
    fn services_parse_by_id_and_by_name() {
        assert_eq!(ProviderKind::parse(" OpenRouter "), Some(ProviderKind::OpenRouter));
        assert_eq!(ProviderKind::parse("claude"), Some(ProviderKind::Anthropic));
        assert_eq!(ProviderKind::parse("openai"), ProviderKind::parse("ChatGPT"));
        assert_eq!(ProviderKind::parse("bedrock"), None);
        assert_eq!(serde_json::to_value(ProviderKind::OpenRouter).unwrap(), "openrouter");
        assert_eq!(owner_of("sk-ant-api03-x"), Some(ProviderKind::Anthropic));
        assert_eq!(owner_of("sk-abc"), None);
    }
}
