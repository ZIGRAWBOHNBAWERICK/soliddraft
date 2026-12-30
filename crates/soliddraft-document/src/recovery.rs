//! Recovery copies: what autosave writes while a document has unsaved changes, so the
//! work survives a crash.
//!
//! A recovery copy is one file in a recovery folder, `<id>.<extension>.recovery`, such
//! as `3f0c2a4e-….dwprt.recovery`. It is a zip of:
//!
//! - `recovery.json`: the [`Record`]: the document's id, kind and name, the path of the
//!   user's file (none for a document never saved), when the copy was written and the
//!   copy's revision.
//! - `document`: the document file's bytes, stored as the document's own writer made
//!   them. Restoring opens these bytes as the document.
//! - `files/0`, `files/1` and so on: the documents this one shows that are in no file, such
//!   as a part made for an assembly before its first save. [`Record::files`] says which.
//!
//! Copies are written atomically ([`save_atomic`]) into the recovery folder only; the
//! user's own file is never touched. A copy that cannot be read whole (a torn write
//! from before atomic saves, a full disk, a file from a newer SolidDraft) is reported
//! by [`scan`] and skipped, never opened.
//!
//! [`RecoveryCopy::standing`] offers copies whose documents were never saved, whose
//! files are gone, or whose revisions differ from their files. Modification times do
//! not establish which branch superseded another. The app keeps one recovery folder
//! per running session and decides which sessions ended without closing.

use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

// `std::time::SystemTime` itself on the desktop; the browser's clock on the web.
use web_time::SystemTime;

use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

use crate::hash::ContentHash;
use crate::id::DocumentId;
use crate::kind::{DocKind, format_major};
use crate::manifest::{EnvelopeError, Package, identify, identify_file};
use crate::save::save_atomic;

/// The format tag of `recovery.json`.
pub const FORMAT: &str = "soliddraft-recovery/1";
/// The extension recovery copies end in, without the dot.
pub const EXTENSION: &str = "recovery";

const RECORD: &str = "recovery.json";
const DOCUMENT: &str = "document";
/// The entries of a document that a file keeps beside its revision: how it is shown.
const SHOWN: [&str; 2] = ["settings.json", "view.json"];

/// A document kept with the one that shows it, because no file holds it at this revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeptFile {
    /// The document.
    pub id: DocumentId,
    /// The revision kept.
    pub revision: ContentHash,
    /// The file name it has, or gets when it is first saved.
    pub name: String,
    /// The session held it as an open document, rather than only its bytes at this revision.
    #[serde(default)]
    pub held: bool,
    /// It has never been in a file.
    #[serde(default)]
    pub unsaved: bool,
    /// Its bytes. The copy has them in an entry of their own, and what lists copies leaves
    /// them there.
    #[serde(skip)]
    pub bytes: Arc<[u8]>,
}

/// `recovery.json`: what a recovery copy holds and where its document lives.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// Always [`FORMAT`] for copies this version writes.
    pub format: String,
    /// The document's id.
    pub id: DocumentId,
    /// The document's kind.
    pub kind: DocKind,
    /// The name the app showed for the document.
    pub name: String,
    /// The user's file, or `None` for a document that was never saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// When the copy was written, in milliseconds since the Unix epoch.
    pub written_ms: u64,
    /// The copy's revision: the semantic hash of the document it holds.
    pub revision: ContentHash,
    /// The form that was open on the document with work in it, as the app keeps it. That work
    /// is in no revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_form: Option<serde_json::Value>,
    /// The documents it shows that are in no file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<KeptFile>,
}

fn file_entry(index: usize) -> String {
    format!("files/{index}")
}

impl Record {
    /// A record for a copy written now.
    pub fn new(id: DocumentId, kind: DocKind, name: &str, path: Option<&Path>, revision: ContentHash) -> Record {
        Record {
            format: FORMAT.to_owned(),
            id,
            kind,
            name: name.to_owned(),
            path: path.map(Path::to_path_buf),
            written_ms: millis(SystemTime::now()),
            revision,
            open_form: None,
            files: Vec::new(),
        }
    }

    /// The record without the bytes of its files, for a list of copies.
    pub fn listed(mut self) -> Record {
        for file in &mut self.files {
            file.bytes = Arc::default();
        }
        self
    }

    /// When the copy was written.
    pub fn written(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_millis(self.written_ms)
    }
}

/// Why a recovery copy could not be written or read.
#[derive(Debug, thiserror::Error)]
pub enum RecoveryError {
    /// Reading or writing failed.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// The copy is not a zip archive, or is cut short.
    #[error("damaged: {0}")]
    Archive(#[from] zip::result::ZipError),
    /// `recovery.json` is not valid.
    #[error("damaged record: {0}")]
    Json(#[from] serde_json::Error),
    /// The copy is not one this version reads, or its parts disagree.
    #[error("{0}")]
    Invalid(String),
}

impl From<EnvelopeError> for RecoveryError {
    fn from(e: EnvelopeError) -> RecoveryError {
        RecoveryError::Invalid(format!("the document inside is damaged: {e}"))
    }
}

/// The file name of the recovery copy of a document.
pub fn file_name(id: DocumentId, kind: DocKind) -> String {
    format!("{id}.{}.{EXTENSION}", kind.extension())
}

/// The bytes of a recovery copy of `document` (a document file's bytes): what [`write`]
/// puts in a file and the browser keeps in its own storage.
pub fn encode(record: &Record, document: &[u8]) -> Result<Vec<u8>, RecoveryError> {
    let deflated = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(DateTime::default());
    // The document is already a zip; compressing it again gains nothing.
    let stored = deflated.compression_method(CompressionMethod::Stored);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(RECORD, deflated)?;
    zip.write_all(serde_json::to_string_pretty(record)?.as_bytes())?;
    zip.start_file(DOCUMENT, stored)?;
    zip.write_all(document)?;
    for (index, file) in record.files.iter().enumerate() {
        zip.start_file(file_entry(index), stored)?;
        zip.write_all(&file.bytes)?;
    }
    Ok(zip.finish()?.into_inner())
}

/// Writes the recovery copy of `document` (a document file's bytes) into `folder`,
/// atomically, and returns its path.
pub fn write(folder: &Path, record: &Record, document: &[u8]) -> Result<PathBuf, RecoveryError> {
    let bytes = encode(record, document)?;
    let path = folder.join(file_name(record.id, record.kind));
    save_atomic(&path, &bytes)?;
    Ok(path)
}

/// Reads a recovery copy: its record, with the bytes of its files, and the document's bytes.
/// The document must be a document file with the record's id and kind, and so must each file.
pub fn read(file: &Path) -> Result<(Record, Vec<u8>), RecoveryError> {
    decode(std::io::BufReader::new(std::fs::File::open(file)?))
}

/// Reads a recovery copy from its bytes, as [`read`] reads one from a file.
pub fn decode<R: Read + std::io::Seek>(copy: R) -> Result<(Record, Vec<u8>), RecoveryError> {
    let mut zip = ZipArchive::new(copy)?;
    let mut record: Record = serde_json::from_slice(&entry(&mut zip, RECORD)?)?;
    if format_major(&record.format, "soliddraft-recovery") != Some(1) {
        return Err(RecoveryError::Invalid(format!("the copy is {}, this version reads {FORMAT}", record.format)));
    }
    let document = entry(&mut zip, DOCUMENT)?;
    let identity = identify(Cursor::new(&document))?;
    if identity.id != record.id || identity.kind != record.kind {
        return Err(RecoveryError::Invalid("the document inside is not the one the record names".into()));
    }
    for (index, file) in record.files.iter_mut().enumerate() {
        let bytes = entry(&mut zip, &file_entry(index))?;
        let identity = identify(Cursor::new(&bytes))?;
        if identity.id != file.id || identity.revision != file.revision {
            return Err(RecoveryError::Invalid(format!("{} inside is not the one the record names", file.name)));
        }
        file.bytes = bytes.into();
    }
    Ok((record, document))
}

fn entry<R: Read + std::io::Seek>(zip: &mut ZipArchive<R>, name: &str) -> Result<Vec<u8>, RecoveryError> {
    let mut bytes = Vec::new();
    zip.by_name(name)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Deletes the recovery copy of a document from `folder`. A copy that is not there is
/// not an error.
pub fn remove(folder: &Path, id: DocumentId, kind: DocKind) -> std::io::Result<()> {
    match std::fs::remove_file(folder.join(file_name(id, kind))) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// A recovery copy found in a folder.
#[derive(Clone, Debug, PartialEq)]
pub struct RecoveryCopy {
    /// Its record.
    pub record: Record,
    /// The copy's file.
    pub file: PathBuf,
}

/// Where a recovery copy stands against the user's file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// The document was never saved: the copy is all there is.
    NeverSaved,
    /// The document's file is no longer where it was.
    FileMissing,
    /// The copy has another revision, or its file cannot be read. Its timestamp need
    /// not be newer than the file's.
    Newer,
    /// The file has the copy's revision, shown the same way, and no form was open: nothing to
    /// recover.
    Saved,
    /// Retained for API compatibility. `RecoveryCopy::standing` no longer returns this.
    Older,
}

impl Standing {
    /// True when the copy holds work the file does not, so it is offered for restore.
    pub fn offered(self) -> bool {
        matches!(self, Standing::NeverSaved | Standing::FileMissing | Standing::Newer)
    }
}

impl RecoveryCopy {
    /// Where the copy stands against the user's file now.
    pub fn standing(&self) -> Standing {
        let Some(path) = &self.record.path else { return Standing::NeverSaved };
        if std::fs::metadata(path).is_err() {
            return Standing::FileMissing;
        }
        match identify_file(path) {
            Ok(saved)
                if self.record.open_form.is_none()
                    && saved.id == self.record.id
                    && saved.kind == self.record.kind
                    && saved.revision == self.record.revision
                    && self.shown_as_in(path) =>
            {
                Standing::Saved
            }
            _ => Standing::Newer,
        }
    }

    /// Whether the file at `path` has how the document is shown, which is in no revision, as
    /// the copy has it.
    fn shown_as_in(&self, path: &Path) -> bool {
        let shown = |package: Result<Vec<u8>, RecoveryError>| {
            let bytes = package.ok()?;
            let mut package = Package::from_bytes(&bytes).ok()?;
            SHOWN.iter().map(|name| package.read(name).ok()).collect::<Option<Vec<_>>>()
        };
        let copy = shown(self.document());
        copy.is_some() && copy == shown(std::fs::read(path).map_err(RecoveryError::from))
    }

    /// The document's bytes, read again from the copy.
    pub fn document(&self) -> Result<Vec<u8>, RecoveryError> {
        read(&self.file).map(|(_, bytes)| bytes)
    }
}

/// A file in a recovery folder that could not be read as a recovery copy.
#[derive(Clone, Debug, PartialEq)]
pub struct Damaged {
    /// The file.
    pub file: PathBuf,
    /// What was wrong with it.
    pub error: String,
}

/// What a recovery folder holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scan {
    /// The copies that read whole, newest first.
    pub copies: Vec<RecoveryCopy>,
    /// The files that did not.
    pub damaged: Vec<Damaged>,
}

/// Reads every recovery copy in `folder`. A damaged copy is listed in
/// [`Scan::damaged`] and skipped; a folder that does not exist holds nothing.
pub fn scan(folder: &Path) -> Scan {
    let mut found = Scan::default();
    let Ok(entries) = std::fs::read_dir(folder) else { return found };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == EXTENSION))
        .collect();
    files.sort();
    for file in files {
        match read(&file) {
            Ok((record, _)) => found.copies.push(RecoveryCopy { record: record.listed(), file }),
            Err(e) => found.damaged.push(Damaged { file, error: e.to_string() }),
        }
    }
    found.copies.sort_by_key(|c| std::cmp::Reverse(c.record.written_ms));
    found
}

fn millis(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{Entry, Manifest, Section, write_package};

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("soliddraft-recovery-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A part file whose truth is `truth`.
    fn part(id: DocumentId, truth: &[u8]) -> (Vec<u8>, ContentHash) {
        let revision = ContentHash::of_bytes(truth);
        let mut m = Manifest::new(id, DocKind::Part, revision.clone());
        m.sections = vec![Section::required("part.json")];
        (write_package(&m, &[Entry::new("part.json", truth)]).unwrap(), revision)
    }

    #[test]
    fn replaced_path_does_not_supersede_another_documents_recovery() {
        let dir = folder("replaced-path");
        let id = DocumentId::new();
        let (bytes, revision) = part(id, b"unsaved");
        let path = dir.join("part.dwprt");
        let mut record = Record::new(id, DocKind::Part, "Unsaved", Some(&path), revision.clone());
        record.written_ms = 1;
        let file = write(&dir, &record, &bytes).unwrap();
        let copy = RecoveryCopy { record, file };
        for truth in [b"other".as_slice(), b"unsaved".as_slice()] {
            let (replacement, _) = part(DocumentId::new(), truth);
            save_atomic(&path, &replacement).unwrap();
            assert!(copy.standing().offered(), "path reuse must not delete unsaved work");
        }
        let mut manifest = Manifest::new(id, DocKind::Assembly, revision);
        manifest.sections = vec![Section::required("assembly.json")];
        save_atomic(&path, &write_package(&manifest, &[Entry::new("assembly.json", b"unsaved")]).unwrap()).unwrap();
        assert!(copy.standing().offered(), "kind must match too");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn copies_round_trip_and_are_replaced_in_place() {
        let dir = folder("round-trip");
        let id = DocumentId::new();
        let (bytes, revision) = part(id, b"{\"v\":1}");
        let record = Record::new(id, DocKind::Part, "Bracket", None, revision);
        let file = write(&dir, &record, &bytes).unwrap();
        assert_eq!(file.file_name().unwrap().to_string_lossy(), format!("{id}.dwprt.recovery"));
        assert_eq!(read(&file).unwrap(), (record.clone(), bytes));
        let (newer, revision) = part(id, b"{\"v\":2}");
        write(&dir, &Record::new(id, DocKind::Part, "Bracket", None, revision), &newer).unwrap();
        let found = scan(&dir);
        assert_eq!(found.copies.len(), 1, "one copy per document");
        assert_eq!(found.copies[0].document().unwrap(), newer);
        assert_eq!(found.copies[0].standing(), Standing::NeverSaved);
        remove(&dir, id, DocKind::Part).unwrap();
        remove(&dir, id, DocKind::Part).unwrap();
        assert_eq!(scan(&dir), Scan::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_copy_is_offered_unless_its_revision_is_saved() {
        let dir = folder("standing");
        let id = DocumentId::new();
        let user = dir.join("user/bracket.dwprt");
        let (saved, saved_revision) = part(id, b"{\"v\":1}");
        save_atomic(&user, &saved).unwrap();
        let (edited, edited_revision) = part(id, b"{\"v\":2}");
        let standing = |revision: &ContentHash, written: SystemTime| {
            let mut record = Record::new(id, DocKind::Part, "bracket", Some(&user), revision.clone());
            record.written_ms = millis(written);
            let file = write(&dir, &record, if *revision == saved_revision { &saved } else { &edited }).unwrap();
            RecoveryCopy { record, file }.standing()
        };
        let later = SystemTime::now() + Duration::from_secs(60);
        let earlier = SystemTime::now() - Duration::from_secs(3600);
        assert_eq!(standing(&edited_revision, later), Standing::Newer);
        assert_eq!(standing(&saved_revision, later), Standing::Saved, "the file holds it already");
        assert_eq!(standing(&edited_revision, earlier), Standing::Newer, "a later save can belong to another branch");
        std::fs::write(&user, b"not a zip").unwrap();
        assert_eq!(standing(&edited_revision, earlier), Standing::Newer, "an unreadable file loses to the copy");
        std::fs::remove_file(&user).unwrap();
        assert_eq!(standing(&edited_revision, earlier), Standing::FileMissing);
        assert!(Standing::Newer.offered() && !Standing::Saved.offered() && !Standing::Older.offered());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn damaged_copies_are_reported_and_skipped() {
        let dir = folder("damaged");
        let id = DocumentId::new();
        let (bytes, revision) = part(id, b"{}");
        let good = write(&dir, &Record::new(id, DocKind::Part, "good", None, revision.clone()), &bytes).unwrap();
        // Cut short, as a write without the rename could have left it.
        let other = DocumentId::new();
        let (bytes, _) = part(other, b"{}");
        let torn = write(&dir, &Record::new(other, DocKind::Part, "torn", None, revision.clone()), &bytes).unwrap();
        let whole = std::fs::read(&torn).unwrap();
        std::fs::write(&torn, &whole[..whole.len() / 2]).unwrap();
        // Not a zip at all.
        std::fs::write(dir.join("noise.dwdrw.recovery"), b"noise").unwrap();
        // A zip whose document is someone else's.
        let stranger = DocumentId::new();
        let (bytes, _) = part(DocumentId::new(), b"{}");
        write(&dir, &Record::new(stranger, DocKind::Part, "stranger", None, revision), &bytes).unwrap();
        // Files that are not copies are none of the scan's business.
        std::fs::write(dir.join("session.lock"), b"").unwrap();

        let found = scan(&dir);
        assert_eq!(found.copies.iter().map(|c| &c.file).collect::<Vec<_>>(), [&good]);
        let mut damaged: Vec<_> = found.damaged.iter().map(|d| d.file.file_name().unwrap().to_owned()).collect();
        damaged.sort();
        let mut expected = vec![
            torn.file_name().unwrap().to_owned(),
            "noise.dwdrw.recovery".into(),
            file_name(stranger, DocKind::Part).into(),
        ];
        expected.sort();
        assert_eq!(damaged, expected);
        assert!(found.damaged.iter().all(|d| !d.error.is_empty()));
        let _ = std::fs::remove_dir_all(dir);
    }
}
