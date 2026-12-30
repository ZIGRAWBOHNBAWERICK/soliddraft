//! The one place SolidDraft finds a folder of the user: settings, the recent list, recovery
//! copies, their material library and the agents' key in [`Kind::Config`], and what they
//! downloaded in [`Kind::Data`].
//!
//! The person's own folders go only to a program that says it is SolidDraft as that person
//! runs it, with [`use_the_persons_folders`], in a build that is not a test build. Everyone
//! else (a test, an example, anything built on these crates) gets a temporary folder, one for
//! each thread, so tests that run side by side in one process share nothing. A test names a
//! folder of its own with [`set_config_dir`]. Naming the person's own folder there, or
//! saving into it, panics with the path.
//!
//! A test build is one with the `test-folders` feature, which the app and the CLI turn on as
//! a dev-dependency: the programs `cargo test` builds and starts cannot reach the person's
//! folders even though they say who they are. No release may be built with that feature.

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Which of the user's folders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Settings and what sits beside them.
    Config,
    /// What SolidDraft downloaded for the user.
    Data,
}

/// A folder of the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserFolder {
    /// Where to read and write.
    pub path: PathBuf,
    /// The settings folder under the product's old name, to read from. Only beside the
    /// person's own folder.
    pub old: Option<PathBuf>,
}

impl UserFolder {
    fn only(path: PathBuf) -> UserFolder {
        UserFolder { path, old: None }
    }
}

/// Names the settings folder, in place of the usual one.
const CONFIG_DIR_VARS: [&str; 2] = ["SOLIDDRAFT_CONFIG_DIR", "DRAFTWELL_CONFIG_DIR"];
const TEST_BUILD: bool = cfg!(any(test, feature = "test-folders"));

static PERSONS_PROGRAM: AtomicBool = AtomicBool::new(false);

/// Says this process is SolidDraft as a person runs it, so it works in their own folders.
/// Only a program's own start calls it. A test build stays out of those folders anyway.
pub fn use_the_persons_folders() {
    PERSONS_PROGRAM.store(true, Ordering::Relaxed);
}

thread_local! {
    static CHOSEN: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static TEMPORARY: Temporary = Temporary::new();
}

/// Points the settings folder somewhere else for this thread, for tests and automation.
/// `None` goes back.
///
/// # Panics
/// When `dir` is in one of the person's own folders and this is not their program.
pub fn set_config_dir(dir: Option<PathBuf>) {
    if let Some(dir) = &dir {
        keep_out(dir);
    }
    CHOSEN.with_borrow_mut(|chosen| *chosen = dir);
}

/// The folder of this kind. None where there is nowhere to keep files: a browser, or a
/// computer with no home folder.
///
/// # Panics
/// In a test build, when `SOLIDDRAFT_CONFIG_DIR` names a folder outside the temporary folder.
pub fn user_folder(kind: Kind) -> Option<UserFolder> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
    let persons = PERSONS_PROGRAM.load(Ordering::Relaxed);
    if kind == Kind::Config {
        if let Some(dir) = CHOSEN.with_borrow(Clone::clone) {
            return Some(UserFolder::only(dir));
        }
        // A program takes the folder its environment names; a test's own process does not.
        if persons && let Some(dir) = CONFIG_DIR_VARS.iter().find_map(std::env::var_os) {
            let dir = PathBuf::from(dir);
            assert!(
                !TEST_BUILD || within(&dir, &std::env::temp_dir()),
                "a test would use a folder of the user: {} (a test names one in the temporary folder)",
                dir.display()
            );
            return Some(UserFolder::only(dir));
        }
    }
    if persons && !TEST_BUILD {
        return persons_folder(kind);
    }
    Some(UserFolder::only(TEMPORARY.with(|folder| folder.of(kind))))
}

/// Panics when a process that is not the person's program is about to save `path` in one of
/// their folders. Every atomic save asks.
pub(crate) fn keep_out(path: &Path) {
    if PERSONS_PROGRAM.load(Ordering::Relaxed) && !TEST_BUILD {
        return;
    }
    let folders = persons_folders(|name| std::env::var_os(name));
    if let Some(folder) = folders.into_iter().find(|folder| within(path, folder)) {
        panic!("a test would touch a folder of the user: {} (in {})", path.display(), folder.display());
    }
}

/// The person's own folder of this kind, from the environment.
fn persons_folder(kind: Kind) -> Option<UserFolder> {
    let base = base(kind, |name| std::env::var_os(name))?;
    let old = (kind == Kind::Config).then(|| base.join("draftwell"));
    Some(UserFolder { path: base.join("soliddraft"), old })
}

/// The system's folder that holds programs' folders of this kind.
fn base(kind: Kind, env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let under_home = |below: &str| env("HOME").map(|home| PathBuf::from(home).join(below));
    if cfg!(target_os = "windows") {
        let name = if kind == Kind::Config { "APPDATA" } else { "LOCALAPPDATA" };
        env(name).map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        under_home("Library/Application Support")
    } else if kind == Kind::Config {
        env("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| under_home(".config"))
    } else {
        // The specification says to ignore a relative one.
        let set = env("XDG_DATA_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
        set.or_else(|| under_home(".local/share"))
    }
}

/// Every folder a person's SolidDraft may keep files in: where the environment puts them,
/// and where they are when no XDG variable moves them.
fn persons_folders(env: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let unmoved = |name: &str| if name.starts_with("XDG_") { None } else { env(name) };
    let mut folders = Vec::new();
    for kind in [Kind::Config, Kind::Data] {
        for base in [base(kind, &env), base(kind, unmoved)].into_iter().flatten() {
            folders.push(base.join("soliddraft"));
            if kind == Kind::Config {
                folders.push(base.join("draftwell"));
            }
        }
    }
    folders
}

/// Whether `path` is `folder` or in it, however either is spelled.
fn within(path: &Path, folder: &Path) -> bool {
    real(path).starts_with(real(folder))
}

/// `path` made absolute, with links followed as far as it exists.
fn real(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut real = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                real.pop();
            }
            part => {
                real.push(part);
                if let Ok(followed) = std::fs::canonicalize(&real) {
                    real = followed;
                }
            }
        }
    }
    real
}

/// A thread's own temporary folder, removed when the thread ends.
struct Temporary(PathBuf);

impl Temporary {
    fn new() -> Temporary {
        static MADE: AtomicU64 = AtomicU64::new(0);
        // The time keeps a process from finding what an earlier one with its number left.
        let time = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH);
        let time = time.map_or(0, |d| d.as_nanos());
        let count = MADE.fetch_add(1, Ordering::Relaxed);
        Temporary(std::env::temp_dir().join(format!("soliddraft-test-{}-{time}-{count}", std::process::id())))
    }

    fn of(&self, kind: Kind) -> PathBuf {
        self.0.join(match kind {
            Kind::Config => "config",
            Kind::Data => "data",
        })
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
