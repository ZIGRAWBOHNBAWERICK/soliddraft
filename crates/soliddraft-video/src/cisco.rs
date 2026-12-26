//! Cisco's OpenH264 binary for Linux: downloaded from Cisco by the user's computer, kept
//! in the user's data folder, turned off or removed by the user.
//!
//! Cisco's patent licence covers only the binary Cisco distributes, on these conditions
//! ([`TERMS`]): the user's computer downloads it from Cisco, the user can turn it off, and
//! the place where they can do that says [`NOTICE`]. So SolidDraft never ships it and never
//! downloads it unasked.

use std::io::Read;
use std::path::PathBuf;

use crate::Status;

/// What has to be shown where the user turns the encoder on and off.
pub const NOTICE: &str = "OpenH264 Video Codec provided by Cisco Systems, Inc.";

/// Cisco's terms for the binary, as Cisco publishes them.
pub const TERMS: &str = include_str!("openh264-binary-license.txt");

/// Where Cisco publishes its binaries.
const FROM: &str = "https://ciscobinary.openh264.org/";

/// The most a binary of Cisco's unpacks to, well above what one is.
const LARGEST: u64 = 16 * 1024 * 1024;

/// The binary for this processor.
fn file_name() -> Option<&'static str> {
    if cfg!(target_arch = "x86_64") {
        Some("libopenh264-2.7.0-linux64.8.so")
    } else if cfg!(target_arch = "aarch64") {
        Some("libopenh264-2.7.0-linux-arm64.8.so")
    } else {
        None
    }
}

const NO_BINARY: &str = "Cisco has no video encoder for this processor";

/// The folder the binary is kept in.
#[derive(Clone, Debug)]
pub struct Store {
    /// The folder.
    pub folder: PathBuf,
}

impl Default for Store {
    fn default() -> Store {
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
        let data = data.unwrap_or_else(|| {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
            home.join(".local/share")
        });
        Store { folder: data.join("soliddraft/openh264") }
    }
}

impl Store {
    /// Whether videos can be made with it now.
    pub fn status(&self) -> Status {
        let Some(name) = file_name() else { return Status::Unavailable(NO_BINARY.into()) };
        if !self.folder.join(name).is_file() {
            Status::Missing
        } else if self.folder.join("off").exists() {
            Status::Off
        } else {
            Status::Ready
        }
    }

    /// The binary to load, when the user has it and has it turned on.
    pub(crate) fn library(&self) -> Result<PathBuf, String> {
        match (self.status(), file_name()) {
            (Status::Ready, Some(name)) => Ok(self.folder.join(name)),
            (Status::Off, _) => Err("Cisco's video encoder is turned off".into()),
            (Status::Unavailable(why), _) => Err(why),
            _ => Err("videos on Linux need Cisco's video encoder, which has not been downloaded".into()),
        }
    }

    /// Downloads the binary from Cisco and turns it on. The caller asks the user first.
    pub fn install(&self) -> Result<(), String> {
        let name = file_name().ok_or(NO_BINARY)?;
        let failed = |why: String| format!("Cisco's video encoder could not be downloaded: {why}");
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .map_err(|e| failed(e.to_string()))?;
        let response = client
            .get(format!("{FROM}{name}.bz2"))
            .send()
            .and_then(reqwest::blocking::Response::error_for_status)
            .map_err(|e| failed(e.to_string()))?;
        let packed = response.bytes().map_err(|e| failed(e.to_string()))?;
        let mut library = Vec::new();
        bzip2::read::BzDecoder::new(&packed[..])
            .take(LARGEST)
            .read_to_end(&mut library)
            .map_err(|e| failed(e.to_string()))?;
        std::fs::create_dir_all(&self.folder).map_err(|e| failed(e.to_string()))?;
        // Written beside its name and moved there once it has proved to be Cisco's. Each
        // download has a file of its own, so two at once do not write into one.
        static DOWNLOADS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let count = DOWNLOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let part = self.folder.join(format!("{name}.{}-{count}.part", std::process::id()));
        std::fs::write(&part, library).map_err(|e| failed(e.to_string()))?;
        if let Err(e) = openh264::OpenH264API::from_blob_path(&part) {
            let _ = std::fs::remove_file(&part);
            return Err(failed(e.to_string()));
        }
        std::fs::rename(&part, self.folder.join(name)).map_err(|e| failed(e.to_string()))?;
        self.set_on(true)
    }

    /// Turns the downloaded binary on or off.
    pub fn set_on(&self, on: bool) -> Result<(), String> {
        let off = self.folder.join("off");
        let done = match on {
            true if off.exists() => std::fs::remove_file(&off),
            false => std::fs::write(&off, b""),
            true => Ok(()),
        };
        done.map_err(|e| format!("cannot change {}: {e}", off.display()))
    }

    /// Removes the downloaded binary.
    pub fn remove(&self) -> Result<(), String> {
        let Some(name) = file_name() else { return Ok(()) };
        let library = self.folder.join(name);
        if library.is_file() {
            std::fs::remove_file(&library).map_err(|e| format!("cannot remove {}: {e}", library.display()))?;
        }
        self.set_on(true)
    }
}
