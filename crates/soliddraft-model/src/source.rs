//! The bytes of an imported file.
//!
//! Every body of a file is a feature of its own, and features are copied into commands, undo
//! steps, scratch parts and jobs. All of them share one [`SourceBytes`]. What is written
//! inside [`by_hash`] names a file by its hash and keeps the bytes in a table, once, so the
//! part file and the journal hold a file once however many bodies it has.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::{self, Write};
use std::ops::Deref;
use std::sync::{Arc, OnceLock};

use serde::de::{DeserializeOwned, Error};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::feature::sha256_hex;

/// A file's bytes, shared by everything that carries them.
#[derive(Clone, Default)]
pub struct SourceBytes(Arc<Held>);

#[derive(Default)]
struct Held {
    bytes: Vec<u8>,
    sha256: OnceLock<String>,
}

impl SourceBytes {
    /// The sha256 of the bytes in lowercase hex, worked out once.
    pub fn sha256(&self) -> &str {
        self.0.sha256.get_or_init(|| sha256_hex(&self.0.bytes))
    }
}

impl From<Vec<u8>> for SourceBytes {
    fn from(bytes: Vec<u8>) -> SourceBytes {
        SourceBytes(Arc::new(Held { bytes, sha256: OnceLock::new() }))
    }
}

impl Deref for SourceBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0.bytes
    }
}

impl PartialEq for SourceBytes {
    fn eq(&self, other: &SourceBytes) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.bytes == other.0.bytes
    }
}

impl Eq for SourceBytes {}

impl PartialEq<[u8]> for SourceBytes {
    fn eq(&self, other: &[u8]) -> bool {
        self.0.bytes == other
    }
}

impl PartialEq<&[u8]> for SourceBytes {
    fn eq(&self, other: &&[u8]) -> bool {
        self.0.bytes == *other
    }
}

impl PartialEq<Vec<u8>> for SourceBytes {
    fn eq(&self, other: &Vec<u8>) -> bool {
        self.0.bytes == *other
    }
}

impl fmt::Debug for SourceBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} bytes", self.len())
    }
}

/// Files by their sha256, each written as lowercase hex so a text file stays deterministic.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sources(BTreeMap<String, SourceBytes>);

impl Sources {
    /// Whether it holds no file.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

thread_local! {
    /// The files named so far inside [`by_hash`].
    static NAMED: RefCell<Option<Sources>> = const { RefCell::new(None) };
}

/// Runs `run` with every file written as its hash, and read back by it. `known` holds the files
/// that may be read; the result comes with those and every file written.
pub fn by_hash<T>(known: Sources, run: impl FnOnce() -> T) -> (T, Sources) {
    struct Outer(Option<Sources>);
    impl Drop for Outer {
        fn drop(&mut self) {
            NAMED.set(self.0.take());
        }
    }
    let outer = Outer(NAMED.take());
    let mut inner = outer.0.clone().unwrap_or_default();
    inner.0.extend(known.0);
    NAMED.set(Some(inner));
    let result = run();
    let named = NAMED.take().unwrap_or_default();
    drop(outer);
    (result, named)
}

/// `value` as JSON with its files named by their hash and left out.
pub(crate) fn named_value(value: &impl Serialize) -> serde_json::Result<Value> {
    by_hash(Sources::default(), || serde_json::to_value(value)).0
}

/// `value` as JSON that holds each file it names once, under `sources`.
pub(crate) fn kept_value(write: impl FnOnce() -> Value) -> Value {
    let (mut value, sources) = by_hash(Sources::default(), write);
    if !sources.is_empty() {
        value["sources"] = serde_json::to_value(sources).expect("hex strings serialize");
    }
    value
}

/// Reads `value`, taking the files it names by hash from `kept`, a `sources` table or nothing.
pub fn read_kept<T: DeserializeOwned>(kept: &Value, value: Value) -> serde_json::Result<T> {
    let sources = if kept.is_null() { Sources::default() } else { Sources::deserialize(kept)? };
    by_hash(sources, || serde_json::from_value(value)).0
}

/// The last field of a written document: the files the fields before it named.
pub(crate) struct Named;

impl Named {
    pub(crate) fn nothing(&self) -> bool {
        NAMED.with_borrow(|named| named.as_ref().is_none_or(Sources::is_empty))
    }
}

impl Serialize for Named {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        NAMED.with_borrow(|named| named.clone().unwrap_or_default()).serialize(s)
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(text, "{byte:02x}").expect("a string takes any text");
    }
    text
}

fn unhex<E: Error>(text: &str) -> Result<SourceBytes, E> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(E::custom("source bytes must be lowercase hex"));
    }
    let digit = |b: u8| if b <= b'9' { b - b'0' } else { b - b'a' + 10 };
    let bytes: Vec<u8> =
        text.as_bytes().as_chunks::<2>().0.iter().map(|two| digit(two[0]) << 4 | digit(two[1])).collect();
    Ok(bytes.into())
}

/// Inside [`by_hash`] the hash of the file, elsewhere the whole file in hex.
impl Serialize for SourceBytes {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let named = NAMED.with_borrow_mut(|named| {
            let named = named.as_mut()?;
            named.0.entry(self.sha256().to_owned()).or_insert_with(|| self.clone());
            Some(())
        });
        match named {
            Some(()) => s.serialize_str(self.sha256()),
            None => s.serialize_str(&hex(self)),
        }
    }
}

impl<'de> Deserialize<'de> for SourceBytes {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<SourceBytes, D::Error> {
        let text = String::deserialize(d)?;
        match NAMED.with_borrow(|named| named.as_ref()?.0.get(&text).cloned()) {
            Some(file) => Ok(file),
            None => unhex(&text),
        }
    }
}

impl Serialize for Sources {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (sha256, file) in &self.0 {
            map.serialize_entry(sha256, &hex(file))?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Sources {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Sources, D::Error> {
        let table = BTreeMap::<String, String>::deserialize(d)?;
        table.into_iter().map(|(sha256, text)| Ok((sha256, unhex(&text)?))).collect::<Result<_, _>>().map(Sources)
    }
}
