//! Which service and model the assistant uses.
//!
//! In order: `SOLIDDRAFT_PROVIDER`, then the service chosen in the settings, then whichever
//! service has a key (Claude first). The model is `SOLIDDRAFT_MODEL`, then the one chosen for
//! that service, then the service's usual first choice.

use crate::key::{self, ApiKey, KeySource};
use crate::provider::{HttpProvider, Provider};
use crate::service::{Model, ProviderKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// Overrides the chosen service: an id such as `anthropic` or `openrouter`.
pub const PROVIDER_VAR: &str = "SOLIDDRAFT_PROVIDER";
/// Overrides the model setting.
pub const MODEL_VAR: &str = "SOLIDDRAFT_MODEL";

/// The assistant's settings, as the app saves them. They never hold a key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, from = "Saved")]
pub struct AssistantSettings {
    /// The service in use. `None` picks by the keys present.
    pub provider: Option<ProviderKind>,
    /// The model chosen on each service.
    pub models: BTreeMap<ProviderKind, Model>,
    /// Where [`ProviderKind::Other`] answers.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub address: String,
    /// Services whose key was given here, and how. A key the environment holds for them is left
    /// alone.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub own: BTreeMap<ProviderKind, Given>,
    /// Whether [`ProviderKind::Other`] was connected without a key. It then gets none, whatever
    /// key turns up for it later.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keyless: bool,
    /// Whether agents on this computer may use the open app.
    pub agents: bool,
}

/// How a service's key was given, which decides where it goes: to whom the person gave it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Given {
    /// On the service's card, or taken away there. It is for the service itself.
    Card,
    /// With `soliddraft key set`, beside the environment. It goes where that sends the service's
    /// requests, as a key kept by an earlier version does.
    Kept,
}

/// The settings as any version saved them.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Saved {
    provider: Option<ProviderKind>,
    models: BTreeMap<ProviderKind, Model>,
    address: String,
    own: BTreeMap<ProviderKind, Given>,
    keyless: bool,
    agents: bool,
    /// Before there were more services, each had a model id of its own.
    anthropic_model: Option<String>,
    openrouter_model: Option<String>,
}

impl From<Saved> for AssistantSettings {
    fn from(saved: Saved) -> Self {
        let Saved { provider, mut models, address, own, keyless, agents, anthropic_model, openrouter_model } = saved;
        for (kind, id) in [(ProviderKind::Anthropic, anthropic_model), (ProviderKind::OpenRouter, openrouter_model)] {
            if let Some(id) = id.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
                models.entry(kind).or_insert_with(|| Model::known(kind, id));
            }
        }
        Self { provider, models, address, own, keyless, agents }
    }
}

/// How a service is reached: with a key, or without one at an address that needs none.
#[derive(Clone, Debug)]
pub struct Access {
    /// The key.
    pub key: Option<ApiKey>,
    /// Where it came from.
    pub source: KeySource,
    /// Where it goes: the address of [`ProviderKind::Other`], or one the environment gives in
    /// place of the service's own, unless the key was given on the card. Empty for a service's
    /// own address.
    pub address: String,
}

impl AssistantSettings {
    /// How a service is reached now, or `None` when it is not connected.
    pub fn access(&self, kind: ProviderKind) -> Option<Access> {
        self.access_with(kind, key::find)
    }

    fn access_with(
        &self,
        kind: ProviderKind,
        find: impl Fn(ProviderKind, bool) -> Option<(ApiKey, KeySource)>,
    ) -> Option<Access> {
        let other = kind == ProviderKind::Other;
        let usable = !other || !self.address.is_empty();
        let usable = usable && !(cfg!(target_arch = "wasm32") && kind.desktop_only());
        if !usable || kind == ProviderKind::Site {
            return None;
        }
        let given = self.own.get(&kind);
        let found = if other && self.keyless { None } else { find(kind, given.is_none()) };
        let (key, source) = match found {
            Some((key, source)) => (Some(key), source),
            // A key that was given and is gone is not the same as none needed.
            None if other && (self.keyless || given.is_none()) => (None, KeySource::NotNeeded),
            None => return None,
        };
        let address = match given {
            _ if other => self.address.clone(),
            Some(Given::Card) => String::new(),
            Some(Given::Kept) | None => kind.environment_address(),
        };
        Some(Access { key, source, address })
    }

    /// The model a service is used with.
    pub fn model(&self, kind: ProviderKind) -> Model {
        self.models.get(&kind).cloned().unwrap_or_else(|| kind.default_model())
    }
}

/// A service with its key and model, ready to connect.
#[derive(Debug)]
pub struct Choice {
    /// The service.
    pub kind: ProviderKind,
    /// The model.
    pub model: Model,
    /// The key.
    pub key: Option<ApiKey>,
    /// Where the key came from.
    pub source: KeySource,
    address: String,
}

impl Choice {
    /// Builds the provider.
    pub fn connect(self) -> Arc<dyn Provider> {
        Arc::new(HttpProvider::new(self.kind, self.key, self.model, &self.address))
    }
}

/// Why no service could be chosen. Displays as a sentence for the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoProvider {
    /// No service is connected.
    NoKey,
    /// The service chosen, by setting or by `SOLIDDRAFT_PROVIDER`, is not connected.
    MissingKey(ProviderKind),
    /// `SOLIDDRAFT_PROVIDER` names no service.
    UnknownProvider(String),
}

impl fmt::Display for NoProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NoProvider::NoKey => {
                write!(f, "No AI is connected yet. Connect Claude, ChatGPT, Gemini or another one in Preferences, AI.")
            }
            NoProvider::MissingKey(kind) => write!(
                f,
                "{kind} is chosen but not connected. Connect it in Preferences, AI, or choose another one there."
            ),
            NoProvider::UnknownProvider(name) => {
                let ids: Vec<&str> = ProviderKind::ALL.iter().map(|k| k.id()).collect();
                write!(f, "{PROVIDER_VAR} is {name:?}, which is not a service. Use one of {}.", ids.join(", "))
            }
        }
    }
}

/// What the environment decides in place of the person.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fixed {
    /// `SOLIDDRAFT_PROVIDER` names the service.
    pub service: bool,
    /// The model `SOLIDDRAFT_MODEL` names, for whichever service is in use.
    pub model: Option<String>,
}

impl Fixed {
    /// What the environment decides now.
    pub fn read() -> Self {
        let set = |var| crate::environment::var(var).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        Self { service: set(PROVIDER_VAR).is_some(), model: set(MODEL_VAR) }
    }

    /// Why something cannot be chosen, for the person.
    pub fn says(&self) -> Option<String> {
        let (vars, what) = match (self.service, &self.model) {
            (true, Some(_)) => (format!("{PROVIDER_VAR} and {MODEL_VAR} are"), "the service and the model"),
            (true, None) => (format!("{PROVIDER_VAR} is"), "the service"),
            (false, Some(_)) => (format!("{MODEL_VAR} is"), "the model"),
            (false, None) => return None,
        };
        Some(format!("{vars} set on this computer and decides {what}. A choice made here counts once that is gone."))
    }
}

/// Chooses the service, its key and its model from the environment, the settings and the
/// keys present.
pub fn choose(settings: &AssistantSettings) -> Result<Choice, NoProvider> {
    let (service, model) = (crate::environment::var(PROVIDER_VAR), crate::environment::var(MODEL_VAR));
    choose_with(settings, &ProviderKind::AUTOMATIC, service, model, key::find)
}

/// The services whose key alone lends a site's AI to its visitors.
const LENT: [ProviderKind; 2] = [ProviderKind::Anthropic, ProviderKind::OpenRouter];

/// Chooses what a site's server lends to its visitors. A key that is there for something else
/// must not put an AI on a public site, so the services that came later are lent only when
/// `SOLIDDRAFT_PROVIDER` names one.
pub fn lend() -> Result<Choice, NoProvider> {
    let (service, model) = (crate::environment::var(PROVIDER_VAR), crate::environment::var(MODEL_VAR));
    choose_with(&AssistantSettings::default(), &LENT, service, model, key::find)
}

fn choose_with(
    settings: &AssistantSettings,
    automatic: &[ProviderKind],
    provider_var: Option<String>,
    model_var: Option<String>,
    find: impl Fn(ProviderKind, bool) -> Option<(ApiKey, KeySource)>,
) -> Result<Choice, NoProvider> {
    let asked = match provider_var.filter(|v| !v.trim().is_empty()) {
        Some(v) => Some(ProviderKind::parse(&v).ok_or(NoProvider::UnknownProvider(v))?),
        None => settings.provider,
    };
    let access = |kind| settings.access_with(kind, &find);
    let (kind, Access { key, source, address }) = match asked {
        Some(kind) => (kind, access(kind).ok_or(NoProvider::MissingKey(kind))?),
        None => automatic.iter().copied().find_map(|k| access(k).map(|found| (k, found))).ok_or(NoProvider::NoKey)?,
    };
    let model = match model_var.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        Some(id) => Model::known(kind, id),
        None => settings.model(kind),
    };
    Ok(Choice { kind, model, key, source, address })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Keys in the environment.
    fn keys(present: &[ProviderKind]) -> impl Fn(ProviderKind, bool) -> Option<(ApiKey, KeySource)> + '_ {
        move |k, environment| {
            (environment && present.contains(&k)).then(|| (ApiKey::new("k").unwrap(), KeySource::Environment(k)))
        }
    }

    fn choose_with(
        settings: &AssistantSettings,
        provider: Option<String>,
        model: Option<String>,
        find: impl Fn(ProviderKind, bool) -> Option<(ApiKey, KeySource)>,
    ) -> Result<Choice, NoProvider> {
        super::choose_with(settings, &ProviderKind::AUTOMATIC, provider, model, find)
    }

    #[test]
    fn a_key_given_in_the_app_is_the_one_used() {
        let both = |_: ProviderKind, environment: bool| {
            let of = |text: &str, source| (ApiKey::new(text).unwrap(), source);
            Some(match environment {
                true => of("from-the-environment", KeySource::Environment(ProviderKind::OpenAi)),
                false => of("typed-on-the-card", KeySource::Device),
            })
        };
        let used =
            |s: &AssistantSettings, kind| s.access_with(kind, both).and_then(|a| a.key).map(|k| k.expose().to_owned());
        let mut s = AssistantSettings::default();
        assert_eq!(used(&s, ProviderKind::OpenAi).unwrap(), "from-the-environment");
        s.own.insert(ProviderKind::OpenAi, Given::Card);
        assert_eq!(used(&s, ProviderKind::OpenAi).unwrap(), "typed-on-the-card");
        // An address connected without a key gets none, whatever turns up for it.
        s.address = "http://localhost:11434/v1".into();
        s.own.insert(ProviderKind::Other, Given::Card);
        s.keyless = true;
        let access = s.access_with(ProviderKind::Other, both).unwrap();
        assert_eq!((access.key, access.source), (None, KeySource::NotNeeded));
        // One connected with a key that is gone is not connected, and is not asked without it.
        s.keyless = false;
        assert!(s.access_with(ProviderKind::Other, |_, _| None).is_none());
        let back: AssistantSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn what_the_environment_decides_is_named() {
        assert_eq!(Fixed::default().says(), None);
        let service = Fixed { service: true, model: None };
        assert!(service.says().unwrap().starts_with("SOLIDDRAFT_PROVIDER is set"));
        let both = Fixed { service: true, model: Some("m".into()) };
        assert!(both.says().unwrap().contains("the service and the model"));
    }

    #[test]
    fn a_site_lends_only_what_was_meant_for_it() {
        let lend = |named: Option<&str>, present: &[ProviderKind]| {
            super::choose_with(&AssistantSettings::default(), &LENT, named.map(str::to_owned), None, keys(present))
                .map(|c| c.kind)
        };
        assert_eq!(lend(None, &[ProviderKind::OpenAi, ProviderKind::Gemini]), Err(NoProvider::NoKey));
        assert_eq!(lend(Some("openai"), &[ProviderKind::OpenAi]), Ok(ProviderKind::OpenAi));
        assert_eq!(lend(None, &[ProviderKind::OpenRouter]), Ok(ProviderKind::OpenRouter));
    }

    #[test]
    fn the_key_present_picks_the_service() {
        let s = AssistantSettings::default();
        let pick = |present: &[ProviderKind]| choose_with(&s, None, None, keys(present)).map(|c| (c.kind, c.model.id));
        assert_eq!(pick(&[ProviderKind::Gemini]), Ok((ProviderKind::Gemini, "gemini-helium".into())));
        assert_eq!(pick(&ProviderKind::ALL), Ok((ProviderKind::Anthropic, crate::DEFAULT_MODEL.into())));
        assert_eq!(pick(&[]), Err(NoProvider::NoKey));
        // A key alone does not say where another address is.
        assert_eq!(pick(&[ProviderKind::Other]), Err(NoProvider::NoKey));
        let local = AssistantSettings { address: "http://localhost:11434/v1".into(), ..Default::default() };
        let c = choose_with(&local, None, None, keys(&[])).unwrap();
        assert_eq!((c.kind, c.source), (ProviderKind::Other, KeySource::NotNeeded));
    }

    #[test]
    fn the_setting_and_the_environment_choose_over_the_keys() {
        let mut s = AssistantSettings { provider: Some(ProviderKind::OpenRouter), ..Default::default() };
        s.models.insert(ProviderKind::OpenRouter, Model::known(ProviderKind::OpenRouter, "openai/gpt-6.3-astra"));
        let c = choose_with(&s, None, None, keys(&ProviderKind::ALL)).unwrap();
        assert_eq!((c.kind, c.model.id.as_str()), (ProviderKind::OpenRouter, "openai/gpt-6.3-astra"));
        let c = choose_with(&s, Some("Anthropic".into()), Some("claude-x".into()), keys(&ProviderKind::ALL)).unwrap();
        assert_eq!((c.kind, c.model.id.as_str()), (ProviderKind::Anthropic, "claude-x"));
        // A service asked for by name does not fall back to another one.
        let e = choose_with(&s, None, None, keys(&[ProviderKind::Anthropic])).unwrap_err();
        assert_eq!(e, NoProvider::MissingKey(ProviderKind::OpenRouter));
        let e = choose_with(&s, Some("bedrock".into()), None, keys(&ProviderKind::ALL)).unwrap_err();
        assert!(matches!(e, NoProvider::UnknownProvider(_)));
        // Disconnecting works for a key the environment holds too.
        let s = AssistantSettings { own: [(ProviderKind::Anthropic, Given::Card)].into(), ..Default::default() };
        assert_eq!(choose_with(&s, None, None, keys(&ProviderKind::ALL)).unwrap().kind, ProviderKind::OpenRouter);
    }

    #[test]
    fn settings_from_before_keep_their_service_and_model() {
        let s: AssistantSettings =
            serde_json::from_str(r#"{"provider":"openrouter","openrouter_model":"anthropic/claude-opus-5"}"#).unwrap();
        assert_eq!(s.provider, Some(ProviderKind::OpenRouter));
        assert_eq!(s.model(ProviderKind::OpenRouter).id, "anthropic/claude-opus-5");
        assert_eq!(s.model(ProviderKind::Anthropic).id, crate::DEFAULT_MODEL);
        let back: AssistantSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }
}
