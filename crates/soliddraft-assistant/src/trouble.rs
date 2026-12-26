//! What went wrong with a service, in words that say what to do about it.

use crate::key::ApiKey;
use crate::provider::ProviderError;
use crate::service::{ProviderKind, is_local};

/// The kinds of trouble a person can do something about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trouble {
    /// The service does not know the key.
    Key,
    /// The account has no credit or no plan.
    Credit,
    /// Too many requests, or the plan's allowance is used up for now.
    Limit,
    /// The account may not use the model, or the service has no such model.
    Model,
    /// The key is good but may not do this.
    Refused,
    /// The conversation is longer than the model can read.
    Long,
    /// The service has a problem of its own.
    Service,
}

fn trouble(error: &ProviderError) -> Option<Trouble> {
    let ProviderError::Api { status, kind, message } = error else { return None };
    let said = message.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|w| said.contains(w) || kind.eq_ignore_ascii_case(w));
    Some(match status {
        402 => Trouble::Credit,
        _ if says(&[
            "credit balance",
            "insufficient_quota",
            "credit_balance_exhausted",
            "insufficient credit",
            "payment_required",
            "creditserror",
            "entitlementerror",
            "insufficient balance",
            "billing",
        ]) =>
        {
            Trouble::Credit
        }
        401 => Trouble::Key,
        _ if says(&[
            "api key not valid",
            "invalid_api_key",
            "authentication_error",
            "authentication",
            "incorrect api key",
            "reported as leaked",
            "api key expired",
        ]) =>
        {
            Trouble::Key
        }
        _ if says(&[
            "context_length_exceeded",
            "prompt is too long",
            "maximum context length",
            "exceeds the context",
        ]) =>
        {
            Trouble::Long
        }
        404 => Trouble::Model,
        _ if says(&["model_not_found", "does not exist", "not a valid model", "no endpoints found"]) => Trouble::Model,
        403 => Trouble::Refused,
        429 => Trouble::Limit,
        _ if says(&["rate_limit_error", "rate_limit_exceeded"]) => Trouble::Limit,
        500..=599 => Trouble::Service,
        _ if says(&["overloaded_error", "api_error", "server_error"]) => Trouble::Service,
        _ => return None,
    })
}

/// Whether the account is out of credit, which waiting does not change.
pub(crate) fn is_out_of_credit(error: &ProviderError) -> bool {
    trouble(error) == Some(Trouble::Credit)
}

/// Whether the service turned the key itself down.
pub(crate) fn is_bad_key(error: &ProviderError) -> bool {
    trouble(error) == Some(Trouble::Key)
}

/// What went wrong and what to do, for the person. The key never shows, even when the
/// service repeats it.
pub fn explain(kind: ProviderKind, key: Option<&ApiKey>, address: &str, error: &ProviderError) -> String {
    let name = if kind == ProviderKind::Other { "The service" } else { kind.label() };
    let page = |url: Option<&str>| url.map(|u| u.trim_start_matches("https://").to_owned());
    match (trouble(error), error) {
        (Some(Trouble::Key), _) if key.is_none() => format!("{name} needs a key. Paste one above."),
        (Some(Trouble::Key), _) => {
            format!("{name} doesn't know this key. Copy the whole key again, or make a new one.")
        }
        (Some(Trouble::Credit), _) => match page(kind.credit_page()) {
            Some(page) => format!("The key works, but the account has no credit. Add some at {page}."),
            None => "The key works, but the account has no credit.".into(),
        },
        (Some(Trouble::Limit), _) => {
            format!("{name} says the account has reached its limit for now. Wait a little, then try again.")
        }
        (Some(Trouble::Model), _) => "This model isn't available with this key. Choose another model.".into(),
        (Some(Trouble::Refused), _) => {
            format!("{name} knows the key but doesn't allow this: {}", told(key, error))
        }
        (Some(Trouble::Long), _) => {
            "This conversation is too long for the model. Start a new one, or choose another model.".into()
        }
        (Some(Trouble::Service), _) => format!("{name} is having trouble right now. Try again in a few minutes."),
        (None, ProviderError::Network(_)) if kind == ProviderKind::Other => unreachable_address(address),
        (None, ProviderError::Network(_)) => {
            format!("Couldn't reach {name}. Check the internet connection, then try again.")
        }
        (None, ProviderError::Cancelled) => "stopped".into(),
        (None, _) => format!("{name} answered: {}", told(key, error)),
    }
}

fn unreachable_address(address: &str) -> String {
    if !cfg!(target_arch = "wasm32") {
        return format!("Nothing answers at {address}. Check the address, and that the program is running.");
    }
    if is_local(address) {
        return format!(
            "This page couldn't reach {address}. Check the program is running and lets web pages in: LM Studio has a \
             CORS switch, and Ollama needs OLLAMA_ORIGINS set to this site."
        );
    }
    format!("This page couldn't reach {address}. Check the address. Some services answer only the desktop app.")
}

/// The service's own words, in a line, without the key.
fn told(key: Option<&ApiKey>, error: &ProviderError) -> String {
    let text = match error {
        ProviderError::Api { message, status, .. } if message.trim().is_empty() => format!("error {status}"),
        ProviderError::Api { message, .. } => message.clone(),
        other => other.to_string(),
    };
    let text = key.map_or_else(|| text.clone(), |k| text.replace(k.expose(), "(your key)"));
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 200 { format!("{}…", line.chars().take(200).collect::<String>()) } else { line }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answers the services gave to a wrong key on 26 December 2026, and what their
    /// documentation says they answer to the rest.
    #[test]
    fn every_service_s_answers_become_plain_words() {
        let say = |kind, status, body: &str| {
            let key = ApiKey::new("sk-secret-0123456789").unwrap();
            explain(kind, Some(&key), "", &ProviderError::read(status, body.into()))
        };
        let unknown = "doesn't know this key";
        for (kind, status, body, expected) in [
            (
                ProviderKind::Anthropic,
                401,
                r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#,
                unknown,
            ),
            (
                ProviderKind::OpenAi,
                401,
                r#"{"error":{"message":"Incorrect API key provided: sk-secret-0123456789.","type":"invalid_request_error","code":"invalid_api_key"}}"#,
                unknown,
            ),
            (
                ProviderKind::Gemini,
                400,
                r#"{"error":{"code":400,"message":"API key not valid. Please pass a valid API key.","status":"INVALID_ARGUMENT"}}"#,
                unknown,
            ),
            (
                ProviderKind::OpenCode,
                401,
                r#"{"error":{"type":"authentication_error","message":"Invalid credential"}}"#,
                unknown,
            ),
            (ProviderKind::OpenRouter, 401, r#"{"error":{"message":"User not found.","code":401}}"#, unknown),
            (
                ProviderKind::Anthropic,
                400,
                r#"{"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API."}}"#,
                "no credit",
            ),
            (
                ProviderKind::OpenAi,
                429,
                r#"{"error":{"message":"You exceeded your current quota","type":"insufficient_quota","code":"credit_balance_exhausted"}}"#,
                "no credit",
            ),
            (
                ProviderKind::Gemini,
                402,
                r#"{"error":{"code":"payment_required","message":"Prepay credit is depleted"}}"#,
                "no credit",
            ),
            (
                ProviderKind::OpenRouter,
                402,
                r#"{"error":{"code":402,"message":"Your account or API key has insufficient credits."}}"#,
                "openrouter.ai/settings/credits",
            ),
            (
                ProviderKind::Gemini,
                429,
                r#"[{"error":{"code":429,"message":"Too many","status":"RESOURCE_EXHAUSTED"}}]"#,
                "limit for now",
            ),
            (
                ProviderKind::OpenAi,
                404,
                r#"{"error":{"message":"The model does not exist","code":"model_not_found"}}"#,
                "Choose another model",
            ),
            (
                ProviderKind::Anthropic,
                529,
                r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
                "having trouble",
            ),
            (ProviderKind::Other, 502, "<html>bad gateway</html>", "having trouble"),
            (
                ProviderKind::OpenAi,
                400,
                r#"{"error":{"message":"Bad header sk-secret-0123456789","type":"invalid_request_error"}}"#,
                "ChatGPT answered: Bad header (your key)",
            ),
        ] {
            let said = say(kind, status, body);
            assert!(said.contains(expected), "{kind} {status}: {said}");
            assert!(!said.contains("sk-secret"), "{said}");
        }
        assert!(!ProviderError::read(429, r#"{"error":{"code":"credit_balance_exhausted"}}"#.into()).retryable());
        assert!(ProviderError::read(429, r#"{"error":{"code":"rate_limit_exceeded"}}"#.into()).retryable());
    }
}
