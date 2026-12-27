//! The envelope every document file shares: a zip whose first entry is `manifest.json`.
//!
//! The manifest says what the file is (id, kind, format of its truth entry), who wrote
//! it, the semantic and geometry hashes of its content, the documents it references,
//! and which sections the file holds and whether each is required. The rule for old
//! readers: refuse a file that has a required section they do not know (they would
//! damage it), and drop optional sections they do not know (caches) without a word.
//!
//! Every release has kept that rule, but the first ones answer a format newer than theirs with
//! a list of the numbers they read. So a file of a format they do not read also has a required
//! section named after its format, with nothing in it ([`Manifest::marked`]): each release that
//! does not read the format says that the file needs a newer SolidDraft.
//!
//! Files written before the envelope have no manifest. [`identify`] still gives them an
//! identity, derived from their content (see [`DocumentId::legacy`]).

use std::io::{Cursor, Read, Seek, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

use crate::hash::{ContentHash, without_format};
use crate::id::DocumentId;
use crate::kind::{DocKind, format_major};
use crate::reference::DocRef;

/// The envelope's format tag.
pub const ENVELOPE: &str = "soliddraft-document/1";
/// The manifest's entry name.
pub const MANIFEST: &str = "manifest.json";
/// The optional preview image entry: a PNG a start page or a file browser can show
/// without opening the document.
pub const THUMBNAIL: &str = "thumbnail.png";

/// Why a document file could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum EnvelopeError {
    /// Reading or writing failed.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// The file is not a zip archive.
    #[error("not a SolidDraft document: {0}")]
    Archive(#[from] zip::result::ZipError),
    /// A JSON entry is not valid.
    #[error("not valid: {0}")]
    Json(#[from] serde_json::Error),
    /// The file was written by a newer SolidDraft, or is not a document this version
    /// knows.
    #[error("{0}")]
    Unsupported(String),
}

/// What a document is called: the name its file was saved under, or the one its script
/// states, and for a standard part its size. The manifest holds it beside the file, so a
/// reader names every part without reading it.
///
/// The one rule of naming: a document is called by the name of its file. A file keeps its
/// name when a size changes, so a standard part's file is called by the name alone and the
/// part by both for as long as its file still has that name. A number in brackets that a
/// browser or a file manager put after the name, to keep two files apart, is not part of
/// it: a part downloaded again as "Bracket (2)" or "Bracket(2)" is still "Bracket". A file called anything
/// else was named by the user, and so is the document. This follows from the manifest and
/// the file each time, so undo, redo and a file renamed elsewhere need nothing of their
/// own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatedName {
    /// What the document is, such as "Plain washer" or "Bracket".
    pub name: String,
    /// Which one it is, such as "M8". It is empty for anything but a standard part.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub size: String,
}

impl StatedName {
    /// What a file saved under `stem` states, for a document with no size.
    pub fn saved(stem: &str) -> StatedName {
        StatedName { name: stem.to_owned(), size: String::new() }
    }

    /// Why a part can't have this name, for people.
    pub fn problem(name: &str, size: &str) -> Option<&'static str> {
        let (name, size) = (name.trim(), size.trim());
        if name.is_empty() {
            return (!size.is_empty()).then_some("Give the part a name beside its size.");
        }
        let refused = |c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c);
        (name.contains(refused) || name.starts_with('.') || name.ends_with('.')).then_some(
            "A part's file is called by its name, so the name can't have / \\ : * ? \" < > | or end in a dot.",
        )
    }

    /// The name and the size: "Plain washer M8".
    pub fn full(&self) -> String {
        format!("{} {}", self.name, self.size).trim_end().to_owned()
    }

    /// What the document is called when its file is called `stem`, without the extension.
    pub fn in_file(&self, stem: &str) -> String {
        if self.names_file(stem) { self.full() } else { stem.to_owned() }
    }

    /// The name a file called `stem` is saved under again: `stem` without the number that
    /// tells two files of one name apart.
    pub fn base_of(&self, stem: &str) -> String {
        if self.names_file(stem) { self.name.clone() } else { stem.to_owned() }
    }

    /// Whether a file called `stem` still has this name, with the number that tells two files
    /// of one name apart or without.
    pub fn names_file(&self, stem: &str) -> bool {
        // Chromium writes " (2)" and Firefox "(2)".
        let number = |rest: &str| {
            let rest = rest.strip_prefix(' ').unwrap_or(rest);
            let digits = rest.strip_prefix('(').and_then(|rest| rest.strip_suffix(')'));
            digits.is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        };
        stem.strip_prefix(&self.name).is_some_and(|rest| rest.is_empty() || number(rest))
    }
}

/// The name a manifest of `reader`'s file states. `None` for a file from before files
/// stated one, and for one that cannot be read.
pub fn stated_name<R: Read + Seek>(reader: R) -> Option<StatedName> {
    Package::new(reader).ok()?.manifest()?.called.clone()
}

/// `manifest.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    /// Always [`ENVELOPE`] for files this version writes.
    pub envelope: String,
    /// The document's id.
    pub id: DocumentId,
    /// The document's kind.
    pub kind: DocKind,
    /// The format tag of the truth entry, such as "soliddraft-part/2".
    pub format: String,
    /// The application that wrote the file, such as "soliddraft 0.1.0".
    pub writer: String,
    /// What the document is called, as [`StatedName`] reads it. Older readers drop it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub called: Option<StatedName>,
    /// The kernel backend whose results the file's caches hold, such as "catallax a778fb4".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kernel: Option<String>,
    /// BLAKE3 over the canonical truth: the revision references pin.
    pub semantic_hash: ContentHash,
    /// BLAKE3 over the canonical truth without names, colours and materials, for kinds
    /// that have geometry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry_hash: Option<ContentHash>,
    /// The sections the file holds.
    pub sections: Vec<Section>,
    /// The documents this one references, as its truth holds them, so an index can
    /// answer "where used" from manifests alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<DocRef>,
}

/// One section of a document file: an entry, or every entry under a folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    /// The entry name, or a folder ending in "/" for every entry under it.
    pub name: String,
    /// True when a reader that does not know the section must refuse the file.
    pub required: bool,
}

impl Section {
    /// A section a reader must understand.
    pub fn required(name: &str) -> Section {
        Section { name: name.to_owned(), required: true }
    }

    /// A section a reader may drop, such as a cache.
    pub fn optional(name: &str) -> Section {
        Section { name: name.to_owned(), required: false }
    }

    /// True when the section holds `entry`.
    pub fn holds(&self, entry: &str) -> bool {
        if self.name.ends_with('/') { entry.starts_with(&self.name) } else { entry == self.name }
    }
}

impl Manifest {
    /// A manifest for a file this version writes.
    pub fn new(id: DocumentId, kind: DocKind, semantic_hash: ContentHash) -> Manifest {
        Manifest {
            envelope: ENVELOPE.to_owned(),
            id,
            kind,
            format: kind.format().to_owned(),
            writer: writer(),
            called: None,
            kernel: None,
            semantic_hash,
            geometry_hash: None,
            sections: Vec::new(),
            references: Vec::new(),
        }
    }

    /// The manifest with the section that names its format, when its format is one the first
    /// releases do not read, and without one that names another.
    pub fn marked(mut self) -> Manifest {
        let (kind, format) = (self.kind, self.format.clone());
        let marks = kind.marks(&format);
        self.sections.retain(|s| kind.version_of(&s.name).is_none() || (marks && s.name == format));
        if marks && self.sections.iter().all(|s| s.name != format) {
            self.sections.push(Section::required(&format));
        }
        self
    }

    /// Checks that this version can read the file: the envelope's major version, the kind, a
    /// format no newer than `newest`, and that every required section is one of `known` or
    /// names such a format.
    pub fn check(&self, kind: DocKind, newest: u32, known: &[&str]) -> Result<(), EnvelopeError> {
        if format_major(&self.envelope, "soliddraft-document") != Some(1) {
            return Err(EnvelopeError::Unsupported(format!(
                "the file's envelope is {}, this version reads {ENVELOPE}",
                self.envelope
            )));
        }
        if self.kind != kind {
            return Err(EnvelopeError::Unsupported(format!("the file is a {}, not a {kind}", self.kind)));
        }
        let required = || self.sections.iter().filter(|s| s.required);
        let newer = |tag: &str| kind.version_of(tag).is_some_and(|version| version > newest);
        if newer(&self.format) || required().any(|s| newer(&s.name)) {
            return Err(EnvelopeError::Unsupported("the file needs a newer SolidDraft".into()));
        }
        let unknown = |s: &&Section| !known.contains(&s.name.as_str()) && kind.version_of(&s.name).is_none();
        if let Some(s) = required().find(unknown) {
            return Err(EnvelopeError::Unsupported(format!(
                "the file needs a newer SolidDraft: it has a required section {} this version does not know",
                s.name
            )));
        }
        Ok(())
    }
}

/// The writer string of this build: "soliddraft 0.1.0".
pub fn writer() -> String {
    format!("soliddraft {}", env!("CARGO_PKG_VERSION"))
}

/// The semantic hash of a document whose truth is one JSON entry: the hash of that
/// entry without its format tag, under the kind's truth entry name.
pub fn semantic_hash(kind: DocKind, truth: &Value) -> ContentHash {
    ContentHash::of_entries([(kind.truth_entry(), &without_format(truth))])
}

/// One entry to write into a document file.
pub struct Entry<'a> {
    /// The entry name.
    pub name: String,
    /// Its bytes.
    pub bytes: std::borrow::Cow<'a, [u8]>,
    /// Deflate it; already compressed data such as PNG is stored as is.
    pub compress: bool,
}

impl<'a> Entry<'a> {
    /// A deflated entry.
    pub fn new(name: impl Into<String>, bytes: impl Into<std::borrow::Cow<'a, [u8]>>) -> Entry<'a> {
        Entry { name: name.into(), bytes: bytes.into(), compress: true }
    }

    /// An entry stored without compression.
    pub fn stored(name: impl Into<String>, bytes: impl Into<std::borrow::Cow<'a, [u8]>>) -> Entry<'a> {
        Entry { name: name.into(), bytes: bytes.into(), compress: false }
    }
}

/// A document file's bytes: the manifest first, then `entries` in order. Entries carry
/// a fixed timestamp, so the same content always gives the same bytes. Every entry must
/// belong to a section the manifest lists. The manifest is written [marked](Manifest::marked).
pub fn write_package(manifest: &Manifest, entries: &[Entry<'_>]) -> Result<Vec<u8>, EnvelopeError> {
    let manifest = &manifest.clone().marked();
    if let Some(e) = entries.iter().find(|e| !manifest.sections.iter().any(|s| s.holds(&e.name))) {
        return Err(EnvelopeError::Unsupported(format!("entry {} is in no section of the manifest", e.name)));
    }
    // The zip writer marks entries as made on DOS when it runs on Windows; Unix attributes
    // everywhere keep a package's bytes the same on every system.
    let deflated = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(DateTime::default())
        .system(zip::System::Unix);
    let stored = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .last_modified_time(DateTime::default())
        .system(zip::System::Unix);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(MANIFEST, deflated)?;
    zip.write_all((serde_json::to_string_pretty(manifest)? + "\n").as_bytes())?;
    for e in entries {
        zip.start_file(e.name.as_str(), if e.compress { deflated } else { stored })?;
        zip.write_all(&e.bytes)?;
    }
    Ok(zip.finish()?.into_inner())
}

/// A document file opened for reading. Clones share the parsed entry list, so a
/// reader per thread costs no second parse.
#[derive(Clone)]
pub struct Package<R: Read + Seek> {
    zip: ZipArchive<R>,
    manifest: Option<Manifest>,
}

impl<'a> Package<Cursor<&'a [u8]>> {
    /// Opens a document file from its bytes.
    pub fn from_bytes(bytes: &'a [u8]) -> Result<Self, EnvelopeError> {
        Package::new(Cursor::new(bytes))
    }
}

impl<R: Read + Seek> Package<R> {
    /// Opens a document file. A file without a manifest opens with
    /// [`Package::manifest`] `None`: it predates the envelope.
    pub fn new(reader: R) -> Result<Self, EnvelopeError> {
        let mut zip = ZipArchive::new(reader)?;
        let manifest = match read_entry(&mut zip, MANIFEST)? {
            Some(bytes) => Some(serde_json::from_slice::<Manifest>(&bytes)?),
            None => None,
        };
        Ok(Package { zip, manifest })
    }

    /// The manifest, or `None` for a file from before the envelope.
    pub fn manifest(&self) -> Option<&Manifest> {
        self.manifest.as_ref()
    }

    /// An entry's bytes, or `None` when the file has no such entry.
    pub fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>, EnvelopeError> {
        read_entry(&mut self.zip, name)
    }

    /// An entry as text.
    pub fn read_text(&mut self, name: &str) -> Result<Option<String>, EnvelopeError> {
        match self.read(name)? {
            Some(bytes) => Ok(Some(
                String::from_utf8(bytes).map_err(|_| EnvelopeError::Unsupported(format!("{name} is not UTF-8")))?,
            )),
            None => Ok(None),
        }
    }

    /// Every entry name, in file order.
    pub fn names(&self) -> Vec<String> {
        self.zip.file_names().filter_map(Result::ok).map(|n| n.into_owned()).collect()
    }
}

fn read_entry<R: Read + Seek>(zip: &mut ZipArchive<R>, name: &str) -> Result<Option<Vec<u8>>, EnvelopeError> {
    match zip.by_name(name) {
        Ok(mut f) => {
            let mut bytes = Vec::new();
            f.read_to_end(&mut bytes)?;
            Ok(Some(bytes))
        }
        Err(zip::result::ZipError::FileNotFound) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// What the index and the resolver need to know about a document file without opening
/// it as a document.
#[derive(Clone, Debug, PartialEq)]
pub struct Identity {
    /// The document's id.
    pub id: DocumentId,
    /// Its kind.
    pub kind: DocKind,
    /// Its current revision: the semantic hash.
    pub revision: ContentHash,
    /// The documents it references.
    pub references: Vec<DocRef>,
    /// True for a file from before the envelope, whose id is derived from its content.
    pub legacy: bool,
}

/// The identity of a document file, read from its manifest, or derived from the content
/// of a file from before the envelope.
pub fn identify<R: Read + Seek>(reader: R) -> Result<Identity, EnvelopeError> {
    let mut package = Package::new(reader)?;
    if let Some(m) = package.manifest() {
        return Ok(Identity {
            id: m.id,
            kind: m.kind,
            revision: m.semantic_hash.clone(),
            references: m.references.clone(),
            legacy: false,
        });
    }
    // A part before the envelope: recipe.json and meta.json.
    if let Some(text) = package.read(LEGACY_PART_TRUTH)? {
        let truth: Value = serde_json::from_slice(&text)?;
        return Ok(legacy_identity(DocKind::Part, &truth, Vec::new()));
    }
    // A drawing before the envelope: meta.json and drawing.json with a model reference.
    if let Some(text) = package.read(DocKind::Drawing.truth_entry())? {
        let truth: Value = serde_json::from_slice(&text)?;
        let references = DocRef::from_legacy_model(&truth["model"]).into_iter().collect();
        return Ok(legacy_identity(DocKind::Drawing, &truth, references));
    }
    Err(EnvelopeError::Unsupported("not a SolidDraft document: no manifest".into()))
}

/// The identity of a document file on disk.
pub fn identify_file(path: &Path) -> Result<Identity, EnvelopeError> {
    identify(std::io::BufReader::new(std::fs::File::open(path)?))
}

/// The thumbnail PNG of a document file, or `None` when it has none.
pub fn thumbnail(path: &Path) -> Result<Option<Vec<u8>>, EnvelopeError> {
    Package::new(std::io::BufReader::new(std::fs::File::open(path)?))?.read(THUMBNAIL)
}

/// The thumbnail PNG of a document file's bytes, such as a file the browser keeps.
pub fn thumbnail_of(bytes: &[u8]) -> Result<Option<Vec<u8>>, EnvelopeError> {
    Package::new(std::io::Cursor::new(bytes))?.read(THUMBNAIL)
}

/// The truth entry of a part file from before the envelope.
pub const LEGACY_PART_TRUTH: &str = "recipe.json";

/// The identity of a pre-envelope file of `kind` whose truth is `truth`: its revision
/// is the semantic hash of that truth, and its id derives from the revision.
pub fn legacy_identity(kind: DocKind, truth: &Value, references: Vec<DocRef>) -> Identity {
    let revision = semantic_hash(kind, truth);
    Identity { id: DocumentId::legacy(kind, &revision), kind, revision, references, legacy: true }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn manifest() -> Manifest {
        let mut m = Manifest::new(DocumentId::new(), DocKind::Part, ContentHash::of_bytes(b"x"));
        m.sections = vec![Section::required("part.json"), Section::optional("cache/")];
        m
    }

    #[test]
    fn packages_round_trip_and_repeat() {
        let m = manifest();
        let entries = [Entry::new("part.json", b"{}".as_slice()), Entry::stored("cache/mesh.bin", vec![1, 2, 3])];
        let bytes = write_package(&m, &entries).unwrap();
        assert_eq!(write_package(&m, &entries).unwrap(), bytes, "same content, same bytes");
        let mut p = Package::from_bytes(&bytes).unwrap();
        assert_eq!(p.manifest(), Some(&m));
        assert_eq!(p.names(), ["manifest.json", "part.json", "cache/mesh.bin"]);
        assert_eq!(p.read("cache/mesh.bin").unwrap(), Some(vec![1, 2, 3]));
        assert_eq!(p.read("nothing").unwrap(), None);
        let id = identify(Cursor::new(&bytes)).unwrap();
        assert_eq!((id.id, id.kind, id.legacy), (m.id, DocKind::Part, false));
    }

    #[test]
    fn entries_outside_the_sections_are_refused() {
        let err = write_package(&manifest(), &[Entry::new("stray.json", b"{}".as_slice())]).unwrap_err();
        assert!(err.to_string().contains("stray.json"), "{err}");
    }

    #[test]
    fn unknown_required_sections_refuse_and_unknown_optional_ones_do_not() {
        let mut m = manifest();
        assert!(m.check(DocKind::Part, 2, &["part.json"]).is_ok());
        m.sections.push(Section::optional("cache/shiny/"));
        assert!(m.check(DocKind::Part, 2, &["part.json"]).is_ok());
        m.sections.push(Section::required("mates.json"));
        let err = m.check(DocKind::Part, 2, &["part.json"]).unwrap_err();
        assert!(err.to_string().contains("mates.json"), "{err}");
        assert!(manifest().check(DocKind::Drawing, 4, &["part.json"]).is_err(), "wrong kind");
        let mut newer = manifest();
        let major = format_major(ENVELOPE, "soliddraft-document").unwrap();
        newer.envelope = format!("soliddraft-document/{}", major + 1);
        assert!(newer.check(DocKind::Part, 2, &["part.json"]).is_err(), "newer envelope");
    }

    /// What every release does with a required section it does not know, whatever its format is.
    #[test]
    fn a_format_the_first_releases_do_not_read_is_a_section_they_do_not_know() {
        let kinds = [(DocKind::Part, 11), (DocKind::Assembly, 2), (DocKind::Drawing, 3), (DocKind::Mesh, 1)];
        for (kind, read) in kinds {
            let entry = kind.truth_entry();
            let written = |version: u32| {
                let mut m = Manifest::new(DocumentId::new(), kind, ContentHash::of_bytes(b"x"));
                m.format = format!("{}/{version}", kind.format().split('/').next().unwrap());
                m.sections = vec![Section::required(entry)];
                let bytes = write_package(&m, &[Entry::new(entry, b"{}".as_slice())]).unwrap();
                Package::from_bytes(&bytes).unwrap().manifest().unwrap().clone()
            };
            let names = |m: &Manifest| m.sections.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
            assert_eq!(names(&written(read)), [entry], "{kind}: the same bytes as ever");
            let new = written(read + 1);
            assert_eq!(names(&new), [entry, new.format.as_str()], "{kind}");
            assert!(new.sections[1].required);
            assert_eq!(new.clone().marked(), new);
            assert!(new.check(kind, read + 1, &[entry]).is_ok(), "{kind}: a release that reads it");
            for section in [true, false] {
                let mut m = new.clone();
                m.sections.truncate(if section { 2 } else { 1 });
                let err = m.check(kind, read, &[entry]).unwrap_err().to_string();
                assert_eq!(err, "the file needs a newer SolidDraft");
            }
        }
    }

    #[test]
    fn files_without_a_manifest_get_a_derived_identity() {
        let recipe = json!({"format": "soliddraft-part/1", "name": "p", "features": []});
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(LEGACY_PART_TRUTH, SimpleFileOptions::default()).unwrap();
        zip.write_all(serde_json::to_string_pretty(&recipe).unwrap().as_bytes()).unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        let a = identify(Cursor::new(&bytes)).unwrap();
        assert!(a.legacy && a.id.is_legacy());
        assert_eq!(a.kind, DocKind::Part);
        assert_eq!(a.id, identify(Cursor::new(&bytes)).unwrap().id, "the same file, the same id");
        // The revision ignores the format tag, so the migrated part has the same one.
        let migrated = json!({"format": "soliddraft-part/2", "name": "p", "features": []});
        assert_eq!(a.revision, semantic_hash(DocKind::Part, &migrated));
    }
}
