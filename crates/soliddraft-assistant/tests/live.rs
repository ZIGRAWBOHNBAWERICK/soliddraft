//! No test sees a person's key or reaches a service, unless it is told to.

use soliddraft_assistant::choice::Given;
use soliddraft_assistant::http::{self, HttpRequest};
use soliddraft_assistant::{ApiKey, AssistantSettings, KeySource, NoProvider, ProviderKind, choice, key, live};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Says which half of the test a child process runs.
const CHILD: &str = "SOLIDDRAFT_LIVE_TEST_CHILD";

/// Runs this test again in a process whose environment holds a key for every service.
fn again(half: &str, told: Option<&str>) {
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.args([
        "--exact",
        concat!(module_path!(), "::a_test_sees_no_key_and_reaches_no_service_unless_told_to")
            .split_once("::")
            .unwrap()
            .1,
        "--nocapture",
    ]);
    child.env(CHILD, half).env_remove(live::TESTS_VAR).env("SOLIDDRAFT_NO_KEYCHAIN", "1");
    child.env_remove("SOLIDDRAFT_PROVIDER").env_remove("DRAFTWELL_PROVIDER");
    for kind in ProviderKind::ALL {
        child.env(kind.key_var(), "a-made-up-key");
    }
    child.env("OPENAI_BASE_URL", "http://127.0.0.1:9/v1");
    if let Some(told) = told {
        child.env(live::TESTS_VAR, told);
    }
    let out = child.output().unwrap();
    assert!(out.status.success(), "{half}: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_test_sees_no_key_and_reaches_no_service_unless_told_to() {
    let made_up = ApiKey::new("another-made-up-key").unwrap();
    match std::env::var(CHILD).as_deref() {
        Ok("untold") => {
            assert!(!live::allowed());
            for kind in ProviderKind::ALL {
                assert!(key::find(kind, true).is_none(), "{kind}: a key in the environment");
            }
            assert!(matches!(choice::choose(&AssistantSettings::default()), Err(NoProvider::NoKey)));
            assert!(key::keep(ProviderKind::OpenAi, &made_up).is_err(), "nothing is written to the keychain");
            // The name does not exist, so an attempt would fail with other words.
            let refused = http::finish(http::open(&HttpRequest::get("https://service.invalid/models".into())));
            assert_eq!(refused.err().unwrap().to_string(), "this process may not reach a service");
            // A stand-in on this computer is reached: here, one that has just closed.
            let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
            let tried = http::finish(http::open(&HttpRequest::get(format!("http://{gone}/models"))));
            assert_ne!(tried.err().unwrap().to_string(), "this process may not reach a service");
        }
        Ok("told") => {
            let mut settings = AssistantSettings::default();
            let used = |settings: &AssistantSettings| {
                let access = settings.access(ProviderKind::OpenAi).unwrap();
                (access.key.unwrap().expose().to_owned(), access.source, access.address)
            };
            let given = KeySource::Environment(ProviderKind::OpenAi);
            assert_eq!(used(&settings), ("a-made-up-key".into(), given, "http://127.0.0.1:9/v1".into()));
            // A key given in the app is used in place of the environment's, and goes to the
            // service itself and not where the environment sends its own key.
            settings.own.insert(ProviderKind::OpenAi, Given::Card);
            assert!(settings.access(ProviderKind::OpenAi).is_none());
            key::accept(ProviderKind::OpenAi, &made_up);
            assert_eq!(used(&settings), ("another-made-up-key".into(), KeySource::Session, String::new()));
            // One given on the command line is for where the environment sends the requests.
            settings.own.insert(ProviderKind::OpenAi, Given::Kept);
            let at = "http://127.0.0.1:9/v1".to_owned();
            assert_eq!(used(&settings), ("another-made-up-key".into(), KeySource::Session, at));
        }
        _ => {
            again("untold", None);
            again("untold", Some("0"));
            again("told", Some("1"));
        }
    }
}

/// The Rust files under `dir` that name `what`.
fn naming(dir: &Path, what: &[&str], found: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            naming(&path, what, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).unwrap();
            if what.iter().any(|w| text.contains(w)) {
                found.push(path.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

#[test]
fn only_the_programs_own_starts_allow_it() {
    let crates = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = Vec::new();
    // Written in two parts, so this file does not name them.
    naming(&crates, &[concat!("live::", "allow()"), concat!("allow_", "services()")], &mut found);
    let mut starts: Vec<_> = found.iter().map(|p| p.split("/../").last().unwrap()).collect();
    starts.sort_unstable();
    assert_eq!(
        starts,
        [
            "soliddraft-app/src/main.rs",
            "soliddraft-cli/src/main.rs",
            "soliddraft-server/src/main.rs",
            "soliddraft-web/src/lib.rs"
        ]
    );
}
