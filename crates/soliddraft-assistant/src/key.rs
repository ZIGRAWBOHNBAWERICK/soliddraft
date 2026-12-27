//! The API keys. A service's key is read from its environment variable (such as
//! `ANTHROPIC_API_KEY`), or else from where this device keeps secrets: the OS keychain on the
//! desktop (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows), and
//! the browser's own storage for this site in the browser version.
//!
//! A key is never logged and never written to a settings file: [`ApiKey`] prints as
//! `ApiKey(<redacted>)` and only [`ApiKey::expose`] gives the text, for the request header.

use crate::service::ProviderKind;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, LazyLock, Mutex};

/// Set to `1` to skip the keychain, for tests and headless runs that must not prompt.
pub const NO_KEYCHAIN_VAR: &str = "SOLIDDRAFT_NO_KEYCHAIN";
/// The keychain entries' service name, and the start of the browser's storage names.
pub const KEYCHAIN_SERVICE: &str = "soliddraft";
#[cfg(not(target_arch = "wasm32"))]
const LEGACY_SERVICE: &str = "draftwell";

/// The keychain entry's user name for a service's key.
pub fn keychain_user(kind: ProviderKind) -> String {
    format!("{}-api-key", kind.id())
}

/// An API key. Debug and Display never show it.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    /// Wraps a key. Surrounding whitespace is dropped; an empty key is `None`.
    pub fn new(key: impl Into<String>) -> Option<Self> {
        let key = key.into();
        let trimmed = key.trim();
        if trimmed.is_empty() { None } else { Some(Self(trimmed.to_owned())) }
    }

    /// The key itself, for the request header only.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The key masked for the interface: dots and the last four characters, or only dots
    /// for a key too short to show any of it.
    pub fn masked(&self) -> String {
        let chars: Vec<char> = self.0.chars().collect();
        if chars.len() < 16 {
            return "••••".into();
        }
        format!("••••{}", chars[chars.len() - 4..].iter().collect::<String>())
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(<redacted>)")
    }
}

impl fmt::Display for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Where a key came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeySource {
    /// The service's environment variable, such as `OPENROUTER_API_KEY`.
    Environment(ProviderKind),
    /// This device's own place for secrets.
    Device,
    /// Nowhere yet: the device refused to keep it, so it lasts until the app closes.
    Session,
    /// The address takes requests without a key.
    NotNeeded,
}

impl KeySource {
    /// A short phrase for the interface.
    pub fn describe(self) -> String {
        match self {
            KeySource::Environment(kind) => format!("key from {}", kind.key_var()),
            KeySource::Device if cfg!(target_arch = "wasm32") => "key kept in this browser".into(),
            KeySource::Device => "key from the OS keychain".into(),
            KeySource::Session => "key kept until you close SolidDraft".into(),
            KeySource::NotNeeded => "no key needed".into(),
        }
    }
}

/// A place that keeps keys.
pub trait Vault: Send + Sync {
    /// The key kept for a service, if any.
    fn read(&self, kind: ProviderKind) -> Result<Option<ApiKey>, String>;
    /// Keeps a service's key, in place of any earlier one.
    fn keep(&self, kind: ProviderKind, key: &ApiKey) -> Result<(), String>;
    /// Forgets a service's key. Forgetting none is not an error.
    fn forget(&self, kind: ProviderKind) -> Result<(), String>;
}

/// Keys accepted since the app opened that the device does not have, or not yet.
static SESSION: LazyLock<Memory> = LazyLock::new(Memory::default);
static VAULT: Mutex<Option<Arc<dyn Vault>>> = Mutex::new(None);
/// Held while the device's keys change, so a key forgotten meanwhile does not come back.
static CHANGING: Mutex<()> = Mutex::new(());

/// Reads and keeps keys only in `vault`, for tests: neither the device's keys nor the
/// environment's are seen. `None` goes back.
pub fn use_vault(vault: Option<Arc<dyn Vault>>) {
    SESSION.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    *VAULT.lock().unwrap_or_else(|e| e.into_inner()) = vault;
}

fn vault() -> Arc<dyn Vault> {
    let set = VAULT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    set.unwrap_or_else(|| {
        if !crate::live::allowed() || crate::environment::var(NO_KEYCHAIN_VAR).is_some_and(|v| v == "1") {
            Arc::new(NoVault)
        } else {
            Arc::new(Device)
        }
    })
}

/// Finds a service's key: with `environment`, the environment's first, then the device's. A
/// keychain that cannot be reached (no Secret Service, locked) counts as no key; the reason is
/// logged without the key. A process that is not [`live`](crate::live) sees neither.
pub fn find(kind: ProviderKind, environment: bool) -> Option<(ApiKey, KeySource)> {
    let person = crate::live::allowed() && VAULT.lock().unwrap_or_else(|e| e.into_inner()).is_none();
    if let Some(key) = std::env::var(kind.key_var()).ok().filter(|_| environment && person).and_then(ApiKey::new) {
        return Some((key, KeySource::Environment(kind)));
    }
    if let Ok(Some(key)) = SESSION.read(kind) {
        return Some((key, KeySource::Session));
    }
    match vault().read(kind) {
        Ok(key) => key.map(|k| (k, KeySource::Device)),
        Err(e) => {
            log::debug!("no {kind} key from this device: {e}");
            None
        }
    }
}

/// Uses a service's key from now on. [`settle`] then moves it to the device, which can take as
/// long as a person takes to unlock the keychain.
pub fn accept(kind: ProviderKind, key: &ApiKey) {
    let _ = SESSION.keep(kind, key);
}

/// Keeps an accepted key on this device, unless it was forgotten meanwhile. When the device
/// refuses, the key still works until the app closes, and the error says why.
pub fn settle(kind: ProviderKind) -> Result<(), String> {
    let _one = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(Some(key)) = SESSION.read(kind) else { return Ok(()) };
    let kept = vault().keep(kind, &key);
    if kept.is_ok() {
        let mut waiting = SESSION.0.lock().unwrap_or_else(|e| e.into_inner());
        if waiting.get(&kind) == Some(&key) {
            waiting.remove(&kind);
        }
    } else {
        // An older key must not come back in this one's place when the app opens again.
        let _ = vault().forget(kind);
    }
    kept
}

/// Uses a service's key and keeps it on this device.
pub fn keep(kind: ProviderKind, key: &ApiKey) -> Result<(), String> {
    accept(kind, key);
    settle(kind)
}

/// Forgets a service's key.
pub fn forget(kind: ProviderKind) -> Result<(), String> {
    let _ = SESSION.forget(kind);
    let _one = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    vault().forget(kind)
}

/// An id no other run makes again, for a conversation or a client.
pub(crate) fn fresh_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let half = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", half(), half())
}

/// An id for a tool call, which no other call has: nine letters and digits, which every
/// service takes.
pub(crate) fn call_id() -> String {
    const LETTERS: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut n = u64::from_str_radix(&fresh_id()[..16], 16).unwrap_or_default();
    let mut letter = || {
        let at = (n % 62) as usize;
        n /= 62;
        char::from(LETTERS[at])
    };
    (0..9).map(|_| letter()).collect()
}

/// Keys in memory: a stand-in for a device in tests.
#[derive(Default)]
pub struct Memory(Mutex<HashMap<ProviderKind, ApiKey>>);

impl Vault for Memory {
    fn read(&self, kind: ProviderKind) -> Result<Option<ApiKey>, String> {
        Ok(self.0.lock().unwrap_or_else(|e| e.into_inner()).get(&kind).cloned())
    }

    fn keep(&self, kind: ProviderKind, key: &ApiKey) -> Result<(), String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(kind, key.clone());
        Ok(())
    }

    fn forget(&self, kind: ProviderKind) -> Result<(), String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&kind);
        Ok(())
    }
}

/// A device without a place for secrets.
struct NoVault;

impl Vault for NoVault {
    fn read(&self, _: ProviderKind) -> Result<Option<ApiKey>, String> {
        Ok(None)
    }

    fn keep(&self, _: ProviderKind, _: &ApiKey) -> Result<(), String> {
        Err("the keychain is turned off".into())
    }

    fn forget(&self, _: ProviderKind) -> Result<(), String> {
        Ok(())
    }
}

/// This device's own place for secrets.
struct Device;

#[cfg(not(target_arch = "wasm32"))]
impl Vault for Device {
    fn read(&self, kind: ProviderKind) -> Result<Option<ApiKey>, String> {
        read_with(|service| match entry(service, kind)?.get_password() {
            Ok(text) => Ok(Some(text)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        })
    }

    fn keep(&self, kind: ProviderKind, key: &ApiKey) -> Result<(), String> {
        entry(KEYCHAIN_SERVICE, kind)?.set_password(key.expose()).map_err(|e| e.to_string())
    }

    fn forget(&self, kind: ProviderKind) -> Result<(), String> {
        // Remove both entries so a deleted key cannot reappear through the fallback.
        for service in [KEYCHAIN_SERVICE, LEGACY_SERVICE] {
            match entry(service, kind)?.delete_credential() {
                Ok(()) | Err(keyring_core::Error::NoEntry) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }
}

/// The browser keeps a key in its storage for this site alone. The server never receives
/// it, and it is not in the settings the app exports.
#[cfg(target_arch = "wasm32")]
impl Vault for Device {
    fn read(&self, kind: ProviderKind) -> Result<Option<ApiKey>, String> {
        let text = storage()?.get_item(&page_entry(kind)).map_err(|_| REFUSED.to_owned())?;
        Ok(text.and_then(ApiKey::new))
    }

    fn keep(&self, kind: ProviderKind, key: &ApiKey) -> Result<(), String> {
        storage()?.set_item(&page_entry(kind), key.expose()).map_err(|_| REFUSED.to_owned())
    }

    fn forget(&self, kind: ProviderKind) -> Result<(), String> {
        storage()?.remove_item(&page_entry(kind)).map_err(|_| REFUSED.to_owned())
    }
}

#[cfg(target_arch = "wasm32")]
const REFUSED: &str = "this browser does not let the page keep it";

#[cfg(target_arch = "wasm32")]
fn page_entry(kind: ProviderKind) -> String {
    format!("{KEYCHAIN_SERVICE}-{}", keychain_user(kind))
}

#[cfg(target_arch = "wasm32")]
fn storage() -> Result<web_sys::Storage, String> {
    web_sys::window().and_then(|w| w.local_storage().ok().flatten()).ok_or_else(|| REFUSED.to_owned())
}

#[cfg(not(target_arch = "wasm32"))]
fn read_with(get: impl Fn(&str) -> Result<Option<String>, String>) -> Result<Option<ApiKey>, String> {
    let text = match get(KEYCHAIN_SERVICE)? {
        Some(text) => Some(text),
        None => get(LEGACY_SERVICE)?,
    };
    Ok(text.and_then(ApiKey::new))
}

#[cfg(not(target_arch = "wasm32"))]
fn entry(service: &str, kind: ProviderKind) -> Result<keyring_core::Entry, String> {
    store().map_err(|e| e.to_string())?.build(service, &keychain_user(kind), None).map_err(|e| e.to_string())
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
fn store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Ok(zbus_secret_service_keyring_store::Store::new()?)
}

#[cfg(target_os = "macos")]
fn store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Ok(apple_native_keyring_store::keychain::Store::new()?)
}

#[cfg(target_os = "windows")]
fn store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Ok(windows_native_keyring_store::Store::new()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_keys_are_read_only_when_the_current_entry_is_absent() {
        let old = |service: &str| Ok((service == LEGACY_SERVICE).then(|| "old-key".into()));
        assert_eq!(read_with(old).unwrap().unwrap().expose(), "old-key");
        assert_eq!(read_with(|_| Ok(None)).unwrap(), None);
        for value in ["new-key", ""] {
            let key = read_with(|service| {
                assert_eq!(service, KEYCHAIN_SERVICE, "a current entry blocks the fallback");
                Ok(Some(value.into()))
            })
            .unwrap();
            assert_eq!(key, ApiKey::new(value));
        }
        assert_eq!(read_with(|_| Err("locked".into())), Err("locked".into()));
        // The names keys were kept under before there were more services.
        assert_eq!(keychain_user(ProviderKind::Anthropic), "anthropic-api-key");
        assert_eq!(keychain_user(ProviderKind::OpenRouter), "openrouter-api-key");
    }

    #[test]
    fn key_never_prints() {
        let key = ApiKey::new("  sk-ant-secret ").unwrap();
        assert_eq!(key.expose(), "sk-ant-secret");
        assert!(!format!("{key:?} {key}").contains("secret"));
        assert!(ApiKey::new("   ").is_none());
        assert_eq!(key.masked(), "••••");
        assert_eq!(ApiKey::new("sk-or-v1-0123456789abcdef").unwrap().masked(), "••••cdef");
    }
}
