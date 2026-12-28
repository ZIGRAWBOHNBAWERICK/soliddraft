//! SolidDraft environment variables, with Draftwell names as read-only fallbacks.

use std::ffi::OsString;

/// Reads `name`, using its `DRAFTWELL_*` alias only when it is absent.
pub fn var_os(name: &str) -> Option<OsString> {
    lookup(name, |key| std::env::var_os(key))
}

/// Reads a Unicode value. A present but empty or non-Unicode value blocks its alias.
pub fn var(name: &str) -> Option<String> {
    var_os(name)?.into_string().ok()
}

fn lookup(name: &str, get: impl Fn(&str) -> Option<OsString>) -> Option<OsString> {
    get(name).or_else(|| get(&format!("DRAFTWELL_{}", name.strip_prefix("SOLIDDRAFT_")?)))
}

#[cfg(test)]
mod tests {
    use super::*;
}
