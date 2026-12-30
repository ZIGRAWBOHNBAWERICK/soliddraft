//! The user's folders: a test gets one of its own and never the person's. What needs a
//! person's folder runs in a child of this test program with a scratch home folder, so a
//! fault here cannot touch the files of whoever runs the tests.

use std::path::{Path, PathBuf};
use std::process::Command;

use soliddraft_document::save_atomic;
use soliddraft_document::user_folders::{Kind, set_config_dir, use_the_persons_folders, user_folder};

const CHILD: &str = "SOLIDDRAFT_USER_FOLDERS_CHILD";
const KEPT: &[u8] = b"the person's own";

fn config() -> PathBuf {
    user_folder(Kind::Config).expect("a folder").path
}

/// The settings folder under a home folder, where this platform puts it.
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

/// The home folder this process runs with, in the child.
fn home() -> PathBuf {
    let name = if cfg!(target_os = "windows") { "USERPROFILE" } else { "HOME" };
    PathBuf::from(std::env::var_os(name).expect("a home folder"))
}

/// Runs the test `name` of this file again, with a scratch home folder that holds a settings
/// file, and says what it left there.
fn in_a_scratch_home(name: &str) {
    let home = std::env::temp_dir().join(format!("soliddraft-home-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let settings = settings_under(&home).join("settings.json");
    std::fs::create_dir_all(settings_under(&home)).unwrap();
    std::fs::write(&settings, KEPT).unwrap();
    let test = format!("{}::{name}", module_path!().split_once("::").map_or(module_path!(), |(_, module)| module));
    let out = Command::new(std::env::current_exe().unwrap())
        .args([test.as_str(), "--exact", "--nocapture"])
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
    assert!(out.status.success() && said.contains("1 passed"), "{said}");
    assert_eq!(std::fs::read(&settings).unwrap(), KEPT);
    assert_eq!(std::fs::read_dir(settings_under(&home)).unwrap().count(), 1, "nothing was added");
    let _ = std::fs::remove_dir_all(&home);
}

/// The message `act` panics with.
fn refusal(act: impl FnOnce() + std::panic::UnwindSafe) -> String {
    let panic = std::panic::catch_unwind(act).expect_err("it is refused");
    panic.downcast_ref::<String>().cloned().expect("a message")
}

#[test]
fn each_thread_has_a_temporary_folder_of_its_own() {
    let mine = config();
    assert!(mine.starts_with(std::env::temp_dir()), "{}", mine.display());
    assert_eq!(config(), mine);
    let other = std::thread::spawn(config).join().unwrap();
    assert_ne!(other, mine);

    let named = std::env::temp_dir().join("soliddraft-named");
    set_config_dir(Some(named.clone()));
    assert_eq!(config(), named);
    assert_ne!(std::thread::spawn(config).join().unwrap(), named, "a name holds on its own thread only");
    set_config_dir(None);
    assert_eq!(config(), mine);

    let data = user_folder(Kind::Data).expect("a folder").path;
    assert!(data.starts_with(std::env::temp_dir()) && data != mine, "{}", data.display());
}

#[test]
fn a_test_that_would_touch_the_persons_folder_fails_with_its_path() {
    if std::env::var_os(CHILD).is_none() {
        return in_a_scratch_home("a_test_that_would_touch_the_persons_folder_fails_with_its_path");
    }
    let folder = settings_under(&home());
    for named in [folder.clone(), folder.join("recovery"), folder.join("libraries/..")] {
        let said = refusal(|| set_config_dir(Some(named.clone())));
        assert!(said.contains(&named.display().to_string()), "{said}");
    }
    let file = folder.join("settings.json");
    let said = refusal(|| drop(save_atomic(&file, b"a test's")));
    assert!(said.contains(&file.display().to_string()), "{said}");
    assert_ne!(config(), folder);
}

/// What the two programs say when they start. In a test build it opens nothing.
#[test]
fn a_program_of_a_test_build_stays_out_of_the_persons_folder() {
    if std::env::var_os(CHILD).is_none() {
        return in_a_scratch_home("a_program_of_a_test_build_stays_out_of_the_persons_folder");
    }
    use_the_persons_folders();
    let got = user_folder(Kind::Config).expect("a folder");
    let persons = settings_under(&home());
    if cfg!(feature = "test-folders") {
        assert_ne!(got.path, persons);
        assert_eq!(got.old, None);
    } else {
        assert_eq!(got.path, persons);
        assert_eq!(got.old, Some(persons.with_file_name("draftwell")));
    }
}

#[test]
fn a_program_takes_the_folder_its_environment_names() {
    if std::env::var_os(CHILD).is_none() {
        return in_a_scratch_home("a_program_takes_the_folder_its_environment_names");
    }
    // The child's own environment: a second child, so that nothing here sets variables.
    let outside = std::env::current_dir().unwrap().join("not-temporary");
    let named = std::env::temp_dir().join("soliddraft-from-the-environment");
    if let Some(expected) = std::env::var_os("SOLIDDRAFT_USER_FOLDERS_EXPECT") {
        use_the_persons_folders();
        if expected == "taken" {
            assert_eq!(config(), named);
        } else if cfg!(feature = "test-folders") {
            let said = refusal(|| drop(config()));
            assert!(said.contains(&outside.display().to_string()), "{said}");
        } else {
            assert_eq!(config(), outside);
        }
        return;
    }
    let test = "user_folders::a_program_takes_the_folder_its_environment_names";
    for (folder, expected) in [(&named, "taken"), (&outside, "refused")] {
        let out = Command::new(std::env::current_exe().unwrap())
            .args([test, "--exact", "--nocapture"])
            .env("SOLIDDRAFT_CONFIG_DIR", folder)
            .env("SOLIDDRAFT_USER_FOLDERS_EXPECT", expected)
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && said.contains("1 passed"), "{said}");
    }
}

/// A test, an example or a tool built on these crates must not say it is the person's program.
#[test]
fn only_the_two_programs_ask_for_the_persons_folders() {
    fn naming(folder: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap().filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                naming(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs")
                && std::fs::read_to_string(&path).unwrap().contains(concat!("use_the_persons_", "folders()"))
            {
                found.push(path.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut found = Vec::new();
    naming(crates, &mut found);
    let mut found: Vec<&str> = found.iter().filter_map(|path| path.split_once("crates/")).map(|(_, p)| p).collect();
    found.sort_unstable();
    assert_eq!(
        found,
        [
            "soliddraft-app/src/main.rs",
            "soliddraft-cli/src/main.rs",
            "soliddraft-document/src/user_folders.rs",
            "soliddraft-document/tests/user_folders.rs",
        ]
    );
}
