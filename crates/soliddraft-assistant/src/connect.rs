//! Connecting a service: is the key good, which models does it open, and does one answer.

use crate::http;
use crate::key::ApiKey;
use crate::provider::{HttpProvider, ProviderError};
use crate::service::{Model, ProviderKind, owner_of};
use crate::trouble::{explain, is_bad_key};
use serde_json::Value;

/// What a service said to a good key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The models the key opens. Empty when the service has no list; its models then go by
    /// the name the person types.
    pub models: Vec<Model>,
    /// The model to use: the one asked for if the key opens it, or a good first choice.
    pub model: Option<Model>,
    /// Why the model did not answer, when the key is good but something else is wrong.
    pub trouble: Option<String>,
}

/// Something about a key that shows before any request is made.
pub fn at_a_glance(kind: ProviderKind, key: &str) -> Option<String> {
    let key = key.trim();
    if key.starts_with("sk-ant-oat") {
        return Some("This signs in to a Claude plan, which other apps may not use. Make an API key instead.".into());
    }
    if key.split_whitespace().count() > 1 {
        return Some("This has a space in the middle, so it isn't a key. Copy only the key.".into());
    }
    if !key.is_ascii() {
        return Some("This has characters a key never has. Copy the key again from the service's page.".into());
    }
    let owner = owner_of(key).filter(|owner| *owner != kind && kind != ProviderKind::Other)?;
    Some(format!("This looks like a key for {owner}. Paste it on the {owner} card."))
}

/// Tries a key: lists the models, picks one and, with `ask`, asks it something small, which
/// can cost a little. The error is for the person.
pub async fn connect(
    kind: ProviderKind,
    key: Option<ApiKey>,
    address: &str,
    wanted: Option<Model>,
    ask: bool,
) -> Result<Found, String> {
    let key = key.as_ref();
    let say = |e: &ProviderError| explain(kind, key, address, e);
    let mut plans = vec![false];
    if let Some(request) = key.and_then(|k| kind.key_request(k)) {
        match fetch(&request).await {
            // Go's models come first for someone who pays for Go.
            Ok(_) if kind == ProviderKind::OpenCode => plans = vec![true, false],
            Ok(_) => {}
            // The key is good, without the Go plan.
            Err(ProviderError::Api { status: 403, .. }) if kind == ProviderKind::OpenCode => {}
            Err(e) => return Err(say(&e)),
        }
    }
    let mut models = Vec::new();
    for go in plans {
        match fetch(&kind.list_request(key, address, go)).await {
            Ok(list) => models.extend(kind.read_models(&list, go)),
            // Some addresses have no list. A wrong key is still a wrong key.
            Err(e @ ProviderError::Api { status: 404 | 405 | 501, .. })
                if kind == ProviderKind::Other && !is_bad_key(&e) => {}
            Err(e) => return Err(say(&e)),
        }
    }
    let listed = |m: &Model| models.iter().find(|l| l.id == m.id).cloned();
    let model = match wanted.filter(|m| !m.id.is_empty()) {
        Some(m) if models.is_empty() => Some(m),
        Some(m) => listed(&m).or_else(|| kind.best_of(&models).cloned()),
        None => kind.best_of(&models).cloned(),
    };
    let trouble = match &model {
        Some(_) if !ask => None,
        Some(model) => {
            let provider = HttpProvider::new(kind, key.cloned(), model.clone(), address);
            match provider.try_out().await {
                Err(e) if is_bad_key(&e) => return Err(say(&e)),
                tried => tried.err().map(|e| say(&e)),
            }
        }
        None if kind == ProviderKind::Other => Some("Type the name of the model to use.".into()),
        None => Some("This key opens no model the assistant can use.".into()),
    };
    Ok(Found { models, model, trouble })
}

async fn fetch(request: &http::HttpRequest) -> Result<Value, ProviderError> {
    let answer = http::open(request).await.map_err(ProviderError::Network)?;
    let status = answer.status;
    let text = answer.text().await.map_err(ProviderError::Network)?;
    if status != 200 {
        return Err(ProviderError::read(status, text));
    }
    serde_json::from_str(&text).map_err(|_| ProviderError::Api {
        status,
        kind: "not_a_service".into(),
        message: "this address is not an AI service".into(),
    })
}
