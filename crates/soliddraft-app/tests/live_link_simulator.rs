//! The exported arm and gripper run under control in MuJoCo with the live link on: the
//! simulator moves the joints shown by the ids in the file and finds every link where it
//! has it itself.
//!
//! It runs where `SD_SIMULATOR` names a Python with MuJoCo and `SD_ROBOT_PROOF` the folder
//! the robot tests of soliddraft-scene filled (.github/workflows/robot-files.yml).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::state::AppState;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;

fn call(state: &mut AppState, name: &str, arguments: Value) -> Value {
    let caller = Caller::Mcp { client: "test".into() };
    let out = call_checked(&mut AppTools { state }, name, arguments, &caller);
    assert!(!out.is_error, "{name}: {}", out.content);
    serde_json::from_str(&out.content).unwrap_or_default()
}

#[test]
fn a_running_simulator_drives_the_live_link_by_the_exported_ids() {
    let (Some(python), Some(proof)) = (std::env::var_os("SD_SIMULATOR"), std::env::var_os("SD_ROBOT_PROOF")) else {
        eprintln!("skipping: SD_SIMULATOR and SD_ROBOT_PROOF name no simulator and no robot");
        return;
    };
    let proof = PathBuf::from(proof);
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    call(&mut state, "open", json!({ "path": proof.join("rig/arm.dwasm") }));
    let folder = proof.join("live");
    std::fs::create_dir_all(&folder).unwrap();
    let model = folder.join("arm.xml");
    call(&mut state, "assembly_export_mjcf", json!({ "path": model }));
    let stored = std::fs::read_to_string(&model).unwrap();
    assert_eq!(stored.matches("actuatorfrcrange").count(), 5, "the stored efforts are not in {stored}");

    let session = |state: &AppState| state.assembly.session.as_ref().unwrap().doc.table().worlds().to_vec();
    let revision = state.assembly.session.as_ref().unwrap().doc.revision();
    let rest = session(&state);
    state.set_live_link(true, None).unwrap();
    let address = state.live_link.as_ref().unwrap().address();
    let mut simulator = Command::new(python)
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ci/simulate-robot.py"))
        .arg(&model)
        .arg(proof.join("expected.json"))
        .arg("--link")
        .arg(address.to_string())
        .stdout(Stdio::inherit())
        .spawn()
        .expect("start the simulator");
    let deadline = Instant::now() + Duration::from_secs(600);
    let mut posed = false;
    let done = loop {
        state.service_live_link();
        posed |= session(&state) != rest;
        if let Some(status) = simulator.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            simulator.kill().unwrap();
            panic!("the simulator did not finish");
        }
        std::thread::sleep(Duration::from_micros(200));
    };
    assert!(done.success(), "the simulator found faults, named above");
    assert!(posed, "no pose was shown");
    // With the simulator gone the assembly is as it was.
    let deadline = Instant::now() + Duration::from_secs(60);
    while session(&state) != rest {
        state.service_live_link();
        assert!(Instant::now() < deadline, "the assembled positions did not come back");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(state.assembly.session.as_ref().unwrap().doc.revision(), revision);
    state.set_live_link(false, None).unwrap();
}
