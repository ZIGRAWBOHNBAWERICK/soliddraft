//! The program the tests start stays out of the folders of whoever runs them, also when a
//! test gives it no folder.

use std::process::Command;

#[test]
fn a_started_program_leaves_the_persons_settings_alone() {
    let home = std::env::temp_dir().join(format!("soliddraft-cli-home-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let below = if cfg!(target_os = "windows") {
        "AppData/Roaming"
    } else if cfg!(target_os = "macos") {
        "Library/Application Support"
    } else {
        ".config"
    };
    let settings = home.join(below).join("soliddraft/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, "{\"marker\": \"kept\"}\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_soliddraft"))
        .args(["locations", "add", "drawing-templates"])
        .arg(home.join("templates"))
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("APPDATA", home.join("AppData/Roaming"))
        .env_remove("SOLIDDRAFT_CONFIG_DIR")
        .env_remove("DRAFTWELL_CONFIG_DIR")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{\"marker\": \"kept\"}\n");
    let _ = std::fs::remove_dir_all(&home);
}
