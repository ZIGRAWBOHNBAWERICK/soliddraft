//! The app's writers in a test: the settings, recent list, library and recovery copies of
//! whoever runs the tests stay as they were. The writers run in a child of this test program
//! whose home folder is a scratch one with marked files in it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use soliddraft_app::{file, recovery::Recovery, settings};
use soliddraft_document::AutosavePolicy;

const CHILD: &str = "SOLIDDRAFT_APP_WRITERS_CHILD";
const TEST: &str = "user_folders::the_apps_writers_leave_the_persons_files_alone";

/// Marked files where a person's SolidDraft keeps its own, among them the recovery copy of
/// a session that ended without closing.
const PLANTED: [(&str, &str); 4] = [
    ("settings.json", "{\"marker\": \"kept\"}\n"),
    ("recent.json", "[\"/kept.dwprt\"]\n"),
    ("recovery/session-1-1/session.lock", ""),
    ("recovery/session-1-1/00000000-0000-4000-8000-000000000001.dwprt.recovery", "kept"),
];

fn settings_under(home: &Path) -> PathBuf {
    let below = if cfg!(target_os = "windows") {
        "AppData/Roaming"
    } else if cfg!(target_os = "macos") {
        "Library/Application Support"
    } else {
        ".config"
    };
    home.join(below).join("soliddraft")
}

/// Every file under `folder` with its bytes.
fn files(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut all = BTreeMap::new();
    let mut left = vec![folder.to_path_buf()];
    while let Some(folder) = left.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                left.push(path);
            } else {
                all.insert(path.clone(), std::fs::read(path).unwrap());
            }
        }
    }
    all
}

/// Everything the app writes on its own account, after a test that named a folder has put it
/// back, as the tests that shared a process did to each other.
fn write_everything() {
    let dir = std::env::temp_dir().join(format!("soliddraft-writers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let part = dir.join("part.dwprt");
    std::fs::write(&part, b"a part").unwrap();
    file::set_config_dir(Some(dir.join("config")));
    file::set_config_dir(None);

    settings::save_command_line(&settings::command_line()).unwrap();
    settings::save_layout(&settings::layout()).unwrap();
    settings::save_command_history(&settings::command_history()).unwrap();
    settings::save_material_library(&settings::user_library().unwrap()).unwrap();
    file::remember(&part);
    file::finish_recent();
    file::forget_all();
    file::finish_recent();
    let folder = settings::documents().recovery_folder().expect("a recovery folder");
    Recovery::start(&folder, AutosavePolicy::default()).unwrap().close();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_apps_writers_leave_the_persons_files_alone() {
    if std::env::var_os(CHILD).is_some() {
        return write_everything();
    }
    let home = std::env::temp_dir().join(format!("soliddraft-app-home-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    for (name, text) in PLANTED {
        let path = settings_under(&home).join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let before = files(&home);
    let out = Command::new(std::env::current_exe().unwrap())
        .args([TEST, "--exact", "--nocapture"])
        .env(CHILD, "1")
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("APPDATA", home.join("AppData/Roaming"))
        .env("LOCALAPPDATA", home.join("AppData/Local"))
        .env_remove("SOLIDDRAFT_CONFIG_DIR")
        .env_remove("DRAFTWELL_CONFIG_DIR")
        .output()
        .unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let after = files(&home);
    let changed: Vec<&PathBuf> =
        before.keys().chain(after.keys()).filter(|path| before.get(*path) != after.get(*path)).collect();
    assert!(changed.is_empty(), "the person's files changed: {changed:?}\n{said}");
    assert!(out.status.success() && said.contains("1 passed"), "{said}");
    let _ = std::fs::remove_dir_all(&home);
}
