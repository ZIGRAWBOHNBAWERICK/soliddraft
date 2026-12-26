//! Which service and model the assistant uses.
//!
//! In order: `SOLIDDRAFT_PROVIDER`, then the service chosen in the settings, then whichever
//! service has a key (Claude first). The model is `SOLIDDRAFT_MODEL`, then the one chosen for
//! that service, then the service's usual first choice.

use crate::key::{self, ApiKey, KeySource};
use crate::provider::{HttpProvider, Provider};
use crate::service::{Model, ProviderKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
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
    /// Services the person disconnected although the environment holds a key for them.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub off: BTreeSet<ProviderKind>,
    /// Whether agents on this computer may use the open app.
    pub agents: bool,
}

/// The settings as any version saved them.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Saved {
    provider: Option<ProviderKind>,
    models: BTreeMap<ProviderKind, Model>,
    address: String,
    off: BTreeSet<ProviderKind>,
    agents: bool,
    /// Before there were more services, each had a model id of its own.
    anthropic_model: Option<String>,
    openrouter_model: Option<String>,
}

impl From<Saved> for AssistantSettings {
    fn from(saved: Saved) -> Self {
        let Saved { provider, mut models, address, off, agents, anthropic_model, openrouter_model } = saved;
        for (kind, id) in [(ProviderKind::Anthropic, anthropic_model), (ProviderKind::OpenRouter, openrouter_model)] {
            if let Some(id) = id.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
                models.entry(kind).or_insert_with(|| Model::known(kind, id));
            }
        }
        Self { provider, models, address, off, agents }
    }
}

/// How a service is reached: with a key, or without one at an address that needs none.
#[derive(Clone, Debug)]
pub struct Access {
    /// The key.
    pub key: Option<ApiKey>,
    /// Where it came from.
    pub source: KeySource,
}

impl AssistantSettings {
    /// How a service is reached now, or `None` when it is not connected.
    pub fn access(&self, kind: ProviderKind) -> Option<Access> {
        self.access_with(kind, key::find)
    }

    fn access_with(
        &self,
        kind: ProviderKind,
        find: impl Fn(ProviderKind) -> Option<(ApiKey, KeySource)>,
    ) -> Option<Access> {
        let usable = kind != ProviderKind::Other || !self.address.is_empty();
        let usable = usable && !(cfg!(target_arch = "wasm32") && kind.desktop_only());
        if !usable || kind == ProviderKind::Site {
            return None;
        }
        let found =
            find(kind).filter(|(_, source)| !(self.off.contains(&kind) && matches!(source, KeySource::Environment(_))));
        match found {
            Some((key, source)) => Some(Access { key: Some(key), source }),
            None if kind == ProviderKind::Other => Some(Access { key: None, source: KeySource::NotNeeded }),
            None => None,
        }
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

/// Chooses the service, its key and its model from the environment, the settings and the
/// keys present.
pub fn choose(settings: &AssistantSettings) -> Result<Choice, NoProvider> {
    choose_with(settings, crate::environment::var(PROVIDER_VAR), crate::environment::var(MODEL_VAR), key::find)
}

fn choose_with(
    settings: &AssistantSettings,
    provider_var: Option<String>,
    model_var: Option<String>,
    find: impl Fn(ProviderKind) -> Option<(ApiKey, KeySource)>,
) -> Result<Choice, NoProvider> {
    let asked = match provider_var.filter(|v| !v.trim().is_empty()) {
        Some(v) => Some(ProviderKind::parse(&v).ok_or(NoProvider::UnknownProvider(v))?),
        None => settings.provider,
    };
    let access = |kind| settings.access_with(kind, &find);
    let (kind, Access { key, source }) = match asked {
        Some(kind) => (kind, access(kind).ok_or(NoProvider::MissingKey(kind))?),
        None => ProviderKind::AUTOMATIC
            .into_iter()
            .find_map(|k| access(k).map(|found| (k, found)))
            .ok_or(NoProvider::NoKey)?,
    };
    let model = match model_var.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        Some(id) => Model::known(kind, id),
        None => settings.model(kind),
    };
    Ok(Choice { kind, model, key, source, address: settings.address.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(present: &[ProviderKind]) -> impl Fn(ProviderKind) -> Option<(ApiKey, KeySource)> + '_ {
        move |k| present.contains(&k).then(|| (ApiKey::new("k").unwrap(), KeySource::Environment(k)))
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
        let s = AssistantSettings { off: [ProviderKind::Anthropic].into(), ..Default::default() };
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
