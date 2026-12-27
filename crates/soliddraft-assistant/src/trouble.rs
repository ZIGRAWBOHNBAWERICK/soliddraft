//! What went wrong with a service, in words that say what to do about it.

use crate::key::ApiKey;
use crate::provider::{NO_CODE, ProviderError};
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
    /// The model cannot use tools.
    Tools,
    /// The key is good but may not do this.
    Refused,
    /// The conversation is longer than the model can read.
    Long,
    /// The service has a problem of its own.
    Service,
}

/// The codes the services give, which say what is wrong whatever the words around them are.
fn by_code(code: &str) -> Option<Trouble> {
    Some(match code.to_ascii_lowercase().as_str() {
        "insufficient_quota"
        | "credit_balance_exhausted"
        | "exceeded_current_quota_error"
        | "payment_required"
        | "billing_error"
        | "creditserror"
        | "entitlementerror" => Trouble::Credit,
        "invalid_api_key" | "authentication_error" | "unauthenticated" => Trouble::Key,
        "rate_limit_error" | "rate_limit_exceeded" | "resource_exhausted" => Trouble::Limit,
        "context_length_exceeded" => Trouble::Long,
        "model_not_found" => Trouble::Model,
        "overloaded_error" | "api_error" | "server_error" => Trouble::Service,
        _ => return None,
    })
}

/// What the words say, for an answer whose status and code fit many kinds of trouble.
fn by_words(said: &str) -> Option<Trouble> {
    let says = |words: &[&str]| words.iter().any(|w| said.contains(w));
    if says(&["credit balance", "insufficient credit", "insufficient balance"]) {
        return Some(Trouble::Credit);
    }
    if says(&["api key not valid", "incorrect api key", "invalid api key", "reported as leaked", "api key expired"]) {
        return Some(Trouble::Key);
    }
    if says(&["prompt is too long", "maximum context length", "exceeds the context", "input token count"]) {
        return Some(Trouble::Long);
    }
    let lacks = says(&["not support", "n't support", "unsupported", "no endpoints found that support"]);
    if lacks && says(&["tool", "function call"]) {
        return Some(Trouble::Tools);
    }
    if says(&["model does not exist", "model not found", "not a valid model", "no endpoints found"])
        || (said.contains("model") && says(&["not found", "does not exist"]))
    {
        return Some(Trouble::Model);
    }
    None
}

/// The code comes first, then the status. The words decide only where a service gives neither:
/// they often mention billing or keys for other reasons.
fn trouble(error: &ProviderError) -> Option<Trouble> {
    let ProviderError::Api { status, kind, message } = error else { return None };
    // Some programs call every answer they refuse an error of their own.
    let refused = (400..500).contains(status);
    if let Some(known) = by_code(kind).filter(|t| !(refused && *t == Trouble::Service)) {
        return Some(known);
    }
    // An error inside a stream carries its status, when it has one, as its code.
    let status = if *status == 200 { kind.parse().unwrap_or(200) } else { *status };
    match status {
        401 => return Some(Trouble::Key),
        402 => return Some(Trouble::Credit),
        429 if kind != NO_CODE => return Some(Trouble::Limit),
        500..=599 => return Some(Trouble::Service),
        _ => {}
    }
    by_words(&message.to_lowercase()).or(match status {
        403 => Some(Trouble::Refused),
        404 => Some(Trouble::Model),
        429 => Some(Trouble::Limit),
        _ => None,
    })
}

/// Whether waiting may help.
pub(crate) fn passes(error: &ProviderError) -> bool {
    matches!(trouble(error), Some(Trouble::Limit | Trouble::Service))
        || matches!(error, ProviderError::Api { status: 408 | 409, .. })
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
        (Some(Trouble::Model), ProviderError::Api { status: 404, message, .. })
            if kind == ProviderKind::Other && !message.to_lowercase().contains("model") =>
        {
            not_a_service(address)
        }
        (Some(Trouble::Tools), _) => {
            "This model can't use tools, which the assistant works with. Choose another model.".into()
        }
        (Some(Trouble::Model), _) => "This model isn't available with this key. Choose another model.".into(),
        (Some(Trouble::Refused), _) => {
            format!("{name} knows the key but doesn't allow this: {}", told(key, error))
        }
        (Some(Trouble::Long), _) => {
            "This conversation is too long for the model. Start a new one, or choose another model.".into()
        }
        (Some(Trouble::Service), _) => format!("{name} is having trouble right now. Try again in a few minutes."),
        (None, ProviderError::Network(_)) if !address.is_empty() => unreachable_address(address),
        // A page is not told when it was the clock.
        (None, ProviderError::Network(_)) if cfg!(target_arch = "wasm32") => {
            format!("Couldn't reach {name}. Check the internet connection and this computer's clock, then try again.")
        }
        (None, ProviderError::Network(_)) => {
            format!("Couldn't reach {name}. Check the internet connection, then try again.")
        }
        (None, ProviderError::Untrusted(_)) => {
            let who = if address.is_empty() { name } else { address };
            format!("Couldn't make a safe connection to {who}. Check this computer's date and time, then try again.")
        }
        (None, ProviderError::Unsent(why)) => why.clone(),
        (None, ProviderError::Cancelled) => "stopped".into(),
        (None, _) => format!("{name} answered: {}", told(key, error)),
    }
}

/// Said of an address where something other than an AI service answers.
pub(crate) fn not_a_service(address: &str) -> String {
    format!("Something answers at {address}, but it isn't an AI service. Check the address. Most end in /v1.")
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
            // What a free key says past its requests for the minute. It talks of billing all the same.
            (
                ProviderKind::Gemini,
                429,
                r#"{"error":{"code":429,"message":"You exceeded your current quota, please check your plan and billing details.","status":"RESOURCE_EXHAUSTED"}}"#,
                "limit for now",
            ),
            (
                ProviderKind::OpenAi,
                429,
                r#"{"error":{"message":"Rate limit reached. Visit https://platform.openai.com/account/billing to add a payment method.","type":"tokens","code":"rate_limit_exceeded"}}"#,
                "limit for now",
            ),
            (
                ProviderKind::Other,
                400,
                r#"{"error":{"message":"registry.ollama.ai/library/gemma:2b does not support tools","type":"api_error"}}"#,
                "can't use tools",
            ),
            (
                ProviderKind::OpenRouter,
                404,
                r#"{"error":{"message":"No endpoints found that support tool use.","code":404}}"#,
                "can't use tools",
            ),
            (ProviderKind::Other, 404, "404 page not found", "isn't an AI service"),
            (
                ProviderKind::Other,
                404,
                r#"{"error":{"message":"model 'llama' not found","type":"not_found_error"}}"#,
                "Choose another model",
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
        for passes in [
            r#"{"error":{"code":"rate_limit_exceeded"}}"#,
            r#"{"error":{"code":429,"message":"check your plan and billing details","status":"RESOURCE_EXHAUSTED"}}"#,
        ] {
            assert!(ProviderError::read(429, passes.into()).retryable(), "{passes}");
        }
        // A clock that is wrong is not a missing connection.
        let clock = ProviderError::Untrusted("invalid peer certificate: Expired".into());
        assert!(explain(ProviderKind::Gemini, None, "", &clock).contains("date and time"));
    }
}
