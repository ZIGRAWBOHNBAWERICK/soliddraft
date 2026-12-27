//! Connecting a service: is the key good, which models does it open, and does one answer.

use crate::formats::Api;
use crate::http::{self, HttpRequest};
use crate::key::ApiKey;
use crate::provider::{HttpProvider, ProviderError};
use crate::service::{Model, Place, ProviderKind, in_the_open, owner_of};
use crate::trouble::{explain, is_bad_key, not_a_service};
use serde_json::Value;
use std::time::Duration;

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
    /// Where it answers: the address asked for, or the one near it that turned out to be right.
    pub address: String,
}

/// Why a service is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// A new key: pick a model it opens and try it, which can cost a little.
    Connect,
    /// The person asked to try again, with the model they have.
    Check,
    /// Only to see the list. Nothing that costs is asked, and nothing the person chose changes.
    Look,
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

/// Why a key may not go to an address, which shows before any request is made. An empty address
/// stands for the service's own, which is encrypted.
pub fn unsafe_address(address: &str) -> Option<String> {
    (!address.is_empty() && in_the_open(address) == Some(Place::Internet)).then(|| http::UNENCRYPTED.to_owned())
}

/// Asks a service what a key opens. A model is picked when the key is new or none was chosen;
/// one the person has stays, also when the list lacks it. `address` is as [`HttpProvider::new`] takes it. The error is for the person.
pub async fn connect(
    kind: ProviderKind,
    key: Option<ApiKey>,
    address: &str,
    wanted: Option<Model>,
    why: Why,
) -> Result<Found, String> {
    let key = key.as_ref();
    if key.is_some()
        && let Some(said) = unsafe_address(address)
    {
        return Err(said);
    }
    let say = |e: &ProviderError| explain(kind, key, address, e);
    let mut plans = vec![false];
    if let Some(request) = key.and_then(|k| kind.key_request(k, address)) {
        match fetch(&request).await {
            // Go's models come first for someone who pays for Go.
            Ok(_) if kind == ProviderKind::OpenCode => plans = vec![true, false],
            Ok(_) => {}
            // The key is good, without the Go plan.
            Err(ProviderError::Api { status: 403, .. }) if kind == ProviderKind::OpenCode => {}
            Err(e) => return Err(say(&e)),
        }
    }
    let mut address = address.to_owned();
    let mut models = Vec::new();
    // Whether the service has a list, even an empty one.
    let mut lists = true;
    if kind == ProviderKind::Other {
        let found = look_around(key, &address).await.map_err(|e| match e {
            Some(e) => say(&e),
            None => not_a_service(&address),
        })?;
        (address, lists) = (found.address, found.models.is_some());
        models = found.models.unwrap_or_default();
    } else {
        for go in plans {
            let list = fetch(&kind.list_request(key, &address, go)).await.map_err(|e| say(&e))?;
            models.extend(kind.read_models(&list, go));
        }
    }
    let wanted = wanted.filter(|m| !m.id.is_empty());
    let listed = wanted.as_ref().and_then(|m| models.iter().find(|l| l.id == m.id)).cloned();
    let stays = models.is_empty() || why != Why::Connect;
    let unlisted = listed.is_none() && !models.is_empty();
    let model = listed.or(wanted.filter(|_| stays));
    let unlisted = unlisted && model.is_some();
    let model = model.or_else(|| kind.best_of(&models).cloned());
    let trouble = match &model {
        Some(model) if why == Why::Look => {
            let said = || format!("{} isn't in this service's list. If it doesn't answer, choose another.", model.name);
            unlisted.then(said)
        }
        Some(model) => {
            let provider = HttpProvider::new(kind, key.cloned(), model.clone(), &address);
            match provider.try_out().await {
                Err(e) if is_bad_key(&e) => return Err(say(&e)),
                tried => tried.err().map(|e| explain(kind, key, &address, &e)),
            }
        }
        None if kind == ProviderKind::Other && !lists => Some("Type the name of the model to use.".into()),
        None if kind == ProviderKind::Other => {
            Some("This service has no model yet. Add one there, then try again.".into())
        }
        None => Some("This key opens no model the assistant can use. Try a key from another account.".into()),
    };
    Ok(Found { models, model, trouble, address })
}

/// Where a service answers near an address a person typed.
struct Here {
    address: String,
    /// Its models, when it lists them.
    models: Option<Vec<Model>>,
}

/// Finds the service at an address as people type it, which often lacks the `/v1` at its end.
/// The error is `None` when something else answers there.
async fn look_around(key: Option<&ApiKey>, typed: &str) -> Result<Here, Option<ProviderError>> {
    let kind = ProviderKind::Other;
    let mut addresses = vec![typed.to_owned()];
    if !typed.rsplit('/').next().is_some_and(|end| end.starts_with('v') && end[1..].parse::<u32>().is_ok()) {
        addresses.push(format!("{typed}/v1"));
    }
    for address in &addresses {
        match fetch(&kind.list_request(key, address, false)).await {
            Ok(list) if list["data"].is_array() || list["models"].is_array() => {
                return Ok(Here { address: address.clone(), models: Some(kind.read_models(&list, false)) });
            }
            // Something answers, though not with a list.
            Ok(_) | Err(ProviderError::Api { status: 200 | 300..=399 | 404 | 405 | 501, .. }) => {}
            Err(e) => return Err(Some(e)),
        }
    }
    // Some services have no list. They still know the path that answers, and say what is
    // missing from an empty request, which costs nothing.
    for address in addresses {
        let mut request = HttpRequest::post(format!("{address}{}", Api::Chat.path()), "{}".into());
        kind.sign(&mut request, key);
        request.limit = Duration::from_secs(30);
        match fetch(&request).await {
            Err(e) if is_bad_key(&e) => return Err(Some(e)),
            Err(ProviderError::Api { status: 400 | 403 | 422 | 429 | 500, .. }) => {
                return Ok(Here { address, models: None });
            }
            // A service that looks for the model first says so.
            Err(ProviderError::Api { status: 404, message, .. }) if message.to_lowercase().contains("model") => {
                return Ok(Here { address, models: None });
            }
            Ok(_) | Err(ProviderError::Api { .. }) => {}
            Err(e) => return Err(Some(e)),
        }
    }
    Err(None)
}

async fn fetch(request: &HttpRequest) -> Result<Value, ProviderError> {
    let answer = http::open(request).await?;
    let status = answer.status;
    let text = answer.text().await?;
    if status != 200 {
        return Err(ProviderError::read(status, text));
    }
    serde_json::from_str(&text).map_err(|_| ProviderError::Api {
        status,
        kind: "not_a_service".into(),
        message: "this address is not an AI service".into(),
    })
}
