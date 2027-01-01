//! What differs between the desktop and the browser: file dialogs and writing files.
//!
//! On the desktop a dialog asks for a path and files go to disk. The browser has no file
//! system: saving downloads the file under the name it would have had, and opening
//! uploads files, which arrive a frame or more later through [`take_upload`].

use std::path::{Path, PathBuf};

/// What uploaded files are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// To open: a document, or an assembly with the documents it places.
    Open,
    /// To place in the open assembly.
    Insert,
    /// To import cells into the part's configuration table.
    Parameters,
    /// To run on the open part as a script.
    Script,
    /// To read simulator values back from an edited robot file.
    RobotValues,
    Theme(u32),
    ViewportPicture(u32),
}

impl Purpose {
    pub fn appearance_limit(self) -> Option<usize> {
        match self {
            Self::Theme(_) => Some(crate::theme::THEME_LIMIT),
            Self::ViewportPicture(_) => Some(crate::theme::PICTURE_LIMIT),
            _ => None,
        }
    }
}

pub fn open_appearance_file(purpose: Purpose) -> Option<Result<(String, Vec<u8>), String>> {
    let (title, filter, extension) = match purpose {
        Purpose::Theme(_) => ("Import theme", "SolidDraft theme", "json"),
        Purpose::ViewportPicture(_) => ("Choose viewport picture", "PNG picture", "png"),
        _ => return None,
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::io::Read;
        let path = open_path(title, filter, &[extension])?;
        let name = path.file_name()?.to_string_lossy().into_owned();
        let limit = purpose.appearance_limit()?;
        let read = || -> Result<_, String> {
            let file = std::fs::File::open(&path).map_err(|e| format!("Cannot open {name}: {e}"))?;
            let mut bytes = Vec::new();
            file.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(|e| format!("Cannot read {name}: {e}"))?;
            Ok((name, bytes))
        };
        Some(read())
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (title, filter);
        crate::web::upload(&[extension], false, purpose);
        None
    }
}

/// Opens a table file, with uploaded bytes delivered on a later browser frame.
pub fn open_parameters(extensions: &[&str]) -> Option<PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        open_path("Import configuration table", "Configuration table", extensions)
    }
    #[cfg(target_arch = "wasm32")]
    {
        crate::web::upload(extensions, false, Purpose::Parameters);
        None
    }
}

/// Asks for a script file and reads it. In the browser the file arrives later through
/// [`take_upload`], for [`Purpose::Script`].
pub fn open_script(extensions: &[&str]) -> Option<Result<(String, Vec<u8>), String>> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let path = open_path("Run script", "Script", extensions)?;
        let name = path.file_name()?.to_string_lossy().into_owned();
        Some(std::fs::read(&path).map_err(|e| format!("Cannot read {name}: {e}")).map(|bytes| (name, bytes)))
    }
    #[cfg(target_arch = "wasm32")]
    {
        crate::web::upload(extensions, false, Purpose::Script);
        None
    }
}

/// The endings of the robot files simulator values are read from.
const ROBOT_FILES: &[&str] = &["urdf", "xml", "sdf", "usd", "usda", "usdc", "usdz"];

/// Asks for an edited robot file and reads it. In the browser the file arrives later
/// through [`take_upload`], for [`Purpose::RobotValues`].
pub fn open_robot_file() -> Option<Result<(String, Vec<u8>), String>> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let path = open_path("Read simulator values", "Robot file", ROBOT_FILES)?;
        // The whole path: an OpenUSD file may lay its changes over files beside it.
        let name = path.to_str()?.to_owned();
        Some(std::fs::read(&path).map_err(|e| format!("Cannot read {name}: {e}")).map(|bytes| (name, bytes)))
    }
    #[cfg(target_arch = "wasm32")]
    {
        crate::web::upload(ROBOT_FILES, false, Purpose::RobotValues);
        None
    }
}

/// Files the browser handed over, each with its name, and what they are for.
#[derive(Debug)]
pub struct Uploaded {
    pub purpose: Purpose,
    pub error: Option<String>,
    pub files: Vec<(String, Vec<u8>)>,
}

/// Asks where to save a file. In the browser the file downloads to wherever the browser
/// puts downloads, so this returns `default_name` without asking.
pub fn save_path(title: &str, filter: &str, extension: &str, default_name: &str) -> Option<PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        rfd::FileDialog::new().add_filter(filter, &[extension]).set_file_name(default_name).set_title(title).save_file()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (title, filter, extension);
        Some(PathBuf::from(default_name))
    }
}

/// Asks for a file with one of `extensions` to open. In the browser this starts an
/// upload and returns `None`; the file arrives later through [`take_upload`].
pub fn open_path(title: &str, filter: &str, extensions: &[&str]) -> Option<PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        rfd::FileDialog::new().add_filter(filter, extensions).set_title(title).pick_file()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (title, filter);
        crate::web::upload(extensions, false, Purpose::Open);
        None
    }
}

/// Asks for a document to open, as [`open_path`] does. The browser takes several files
/// at once, so an assembly can be opened with the parts it places, which it has no
/// folder to find.
pub fn open_document(title: &str, filter: &str, extensions: &[&str]) -> Option<PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        open_path(title, filter, extensions)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (title, filter);
        // An assembly saved here with its parts comes back as the zip it was saved in.
        let extensions: Vec<&str> = extensions.iter().copied().chain(["zip"]).collect();
        crate::web::upload(&extensions, true, Purpose::Open);
        None
    }
}

/// Asks for one or more files with one of `extensions`, such as the parts to insert in an
/// assembly. In the browser this starts an upload and returns `None`; the files arrive
/// later through [`take_upload`], for [`Purpose::Insert`].
pub fn open_paths(title: &str, filter: &str, extensions: &[&str]) -> Option<Vec<PathBuf>> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        rfd::FileDialog::new().add_filter(filter, extensions).set_title(title).pick_files()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (title, filter);
        crate::web::upload(extensions, true, Purpose::Insert);
        None
    }
}

/// Asks for a folder, for File locations. The browser has no folders to pick.
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        rfd::FileDialog::new().set_title(title).pick_folder()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = title;
        None
    }
}

/// Writes a file atomically, making its directory first, so a failed write never leaves
/// a half-written file. In the browser the file downloads instead, under the path's file
/// name.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        soliddraft_document::save_atomic(path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "download".into());
        crate::web::download(&name, bytes)
    }
}

/// Writes an export: the file at `path` and the files beside it, such as a STEP file's
/// proof report or a URDF's folder of meshes. On the desktop each is a file. In the
/// browser, where each would be its own download, they arrive as one zip named after the
/// export, each at its place relative to the export's folder.
pub fn write_export(path: &Path, files: Vec<(std::path::PathBuf, Vec<u8>)>) -> Result<(), String> {
    if cfg!(target_arch = "wasm32") && files.len() > 1 {
        let folder = path.parent().unwrap_or(Path::new(""));
        let entries: Vec<(String, Vec<u8>)> = files
            .into_iter()
            .map(|(file, bytes)| {
                let name = match file.strip_prefix(folder) {
                    // A folder written as "./meshes" is the export's own: no "./" in the zip.
                    Ok(inside) => inside
                        .components()
                        .filter(|c| !matches!(c, std::path::Component::CurDir))
                        .map(|c| c.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/"),
                    Err(_) => file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                };
                (name, bytes)
            })
            .collect();
        return write_file(&path.with_extension("zip"), &crate::zip::stored(&entries)?);
    }
    for (file, bytes) in files {
        write_file(&file, &bytes)?;
    }
    Ok(())
}

/// The files the user last uploaded, once they have arrived. Always `None` on the
/// desktop, where opening a file is immediate.
pub fn take_upload() -> Option<Uploaded> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
    #[cfg(target_arch = "wasm32")]
    {
        crate::web::take_upload()
    }
}
