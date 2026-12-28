//! Runs a program in a process of its own, which can be stopped at any point.
//!
//! The engine looks at its clock between a program's steps. A built-in function that never
//! ends, such as sorting a list said to have 2^53 items, takes no step, and a thread that
//! is inside one can't be stopped safely. A process can. So the desktop app and the command
//! line start themselves again as the engine: [`serve_when_asked`] is the first thing in
//! their `main`. The program runs there, and each command it calls is asked for over the
//! pipe between the two and answered here, by the [`Host`], which stays in this process.
//!
//! The engine's process ends itself when the program is well past its time (see
//! [`engine::backstop`]) or this process is gone, and is ended from here when the caller wants no answer any more. A program that
//! brings the engine down ends that process and not the app.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use crate::engine::{self, Finished, Host, Limits, Place, overtime};
use crate::{CANCELLED, Failure};

/// The argument that makes a program the engine.
const FLAG: &str = "--script-engine";

/// The engine's stack. The limits on nesting and depth keep a program well inside it.
const STACK: usize = 64 * 1024 * 1024;

/// How often either side looks at the clock.
const TICK: Duration = Duration::from_millis(25);

const LOST: &str = "The script was stopped because it asked for more than a script can use.";

static ENGINE: OnceLock<PathBuf> = OnceLock::new();

/// Serves as the engine and never returns, when this process was started as one. Otherwise
/// remembers how to start it. Call it before anything else in `main`.
pub fn serve_when_asked() {
    if std::env::args_os().nth(1).is_some_and(|argument| argument == OsStr::new(FLAG)) {
        serve();
    }
    // The link still leads to this program after an update has replaced its file.
    let link = PathBuf::from("/proc/self/exe");
    if let Some(own) = Some(link).filter(|link| link.exists()).or_else(|| std::env::current_exe().ok()) {
        use_engine(own);
    }
}

/// Names the program to start as the engine: one that calls [`serve_when_asked`]. A test
/// needs this, because its own process is the test runner. The first call counts.
pub fn use_engine(path: impl Into<PathBuf>) {
    let _ = ENGINE.set(path.into());
}

/// The program's own time, as the engine's process counts it.
struct Watch {
    /// Since when the program itself runs; none while a command does.
    since: Option<Instant>,
    spent: Duration,
}

/// Writes one message. The other side reads them by line.
fn send(to: &mut impl Write, message: &Json) -> std::io::Result<()> {
    writeln!(to, "{message}")?;
    to.flush()
}

/// Asks this process's parent for each command.
struct Asking {
    answers: Receiver<Json>,
    watch: Arc<Mutex<Watch>>,
    /// The line the program is on, 0 before its first statement.
    line: Arc<AtomicU32>,
}

impl Asking {
    fn watched<T>(&self, change: impl FnOnce(&mut Watch) -> T) -> T {
        change(&mut self.watch.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Host for Asking {
    fn call(&mut self, name: &str, input: &str, place: Place) -> Result<String, String> {
        self.watched(|watch| watch.spent += watch.since.take().map_or(Duration::ZERO, |since| since.elapsed()));
        let asked = send(
            &mut std::io::stdout(),
            &json!({ "call": name, "input": input, "line": place.line, "place": place.call }),
        );
        let answer = asked.ok().and_then(|()| self.answers.recv().ok());
        self.watched(|watch| watch.since = Some(Instant::now()));
        let mut answer = answer.unwrap_or_else(|| std::process::exit(0));
        match (answer["answer"].take(), answer["refused"].take()) {
            (Json::String(answer), _) => Ok(answer),
            (_, Json::String(why)) => Err(why),
            _ => std::process::exit(1),
        }
    }

    fn moved(&mut self, line: u32, _: u32) {
        self.line.store(line, Ordering::Relaxed);
    }
}

fn ending(result: &Result<Finished, Failure>) -> Json {
    match result {
        Ok(finished) => json!({ "printed": finished.printed }),
        Err(failure) => json!({ "failed": failure.message, "line": failure.line }),
    }
}

/// The engine's process: one program from the first line of its input, then the answers to
/// the commands it calls.
fn serve() -> ! {
    let (sender, answers) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Some(message) = line.ok().and_then(|line| serde_json::from_str::<Json>(&line).ok()) else { break };
            if sender.send(message).is_err() {
                break;
            }
        }
        // Nobody waits for this program any more.
        std::process::exit(0);
    });
    let Ok(job) = answers.recv() else { std::process::exit(0) };
    let number = |key: &str| job[key].as_u64().unwrap_or_default();
    let limits = Limits {
        time: Duration::from_millis(number("time")),
        whole: Duration::from_millis(number("whole")),
        memory: number("memory") as usize,
        stack: number("stack") as usize,
        commands: number("commands") as usize,
    };
    let watch = Arc::new(Mutex::new(Watch { since: Some(Instant::now()), spent: Duration::ZERO }));
    let line = Arc::new(AtomicU32::new(0));
    let asking = Asking { answers, watch: watch.clone(), line: line.clone() };
    let running = std::thread::Builder::new().stack_size(STACK).spawn(move || {
        let functions: Vec<&str> = job["functions"].as_array().into_iter().flatten().filter_map(Json::as_str).collect();
        let (result, _) = engine::run(job["source"].as_str().unwrap_or_default(), &functions, asking, limits);
        let _ = send(&mut std::io::stdout(), &ending(&result));
        std::process::exit(0);
    });
    if running.is_err() {
        std::process::exit(1);
    }
    loop {
        std::thread::sleep(TICK);
        let watch = watch.lock().unwrap_or_else(PoisonError::into_inner);
        if watch.since.is_some_and(|since| watch.spent + since.elapsed() > engine::backstop(&limits)) {
            let line = Some(line.load(Ordering::Relaxed)).filter(|line| *line > 0);
            let _ = send(&mut std::io::stdout(), &ending(&Err(Failure::new(overtime(&limits), line))));
            // The lock is still held, so the program can't ask for another command.
            std::process::exit(0);
        }
    }
}

/// The engine's process, ended when this is dropped.
struct Engine(Child);

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start() -> Result<Engine, Failure> {
    let broken = |why: String| Failure::new(format!("The script could not start: {why}."), None);
    let path = ENGINE.get().ok_or_else(|| broken("this program can't run scripts".into()))?;
    let mut command = Command::new(path);
    command.arg(FLAG).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// `CREATE_NO_WINDOW`: no console opens beside the app.
        const NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(NO_WINDOW);
    }
    command.spawn().map(Engine).map_err(|error| broken(error.to_string()))
}

/// Runs `source` as [`engine::run`] does, in a process of its own. `stopped` is asked now
/// and then whether the caller still wants the answer.
pub fn run<H: Host>(
    source: &str,
    functions: &[&str],
    mut host: H,
    limits: Limits,
    stopped: &dyn Fn() -> bool,
) -> (Result<Finished, Failure>, H) {
    let result = drive(source, functions, &mut host, limits, stopped);
    (result, host)
}

fn drive(
    source: &str,
    functions: &[&str],
    host: &mut dyn Host,
    limits: Limits,
    stopped: &dyn Fn() -> bool,
) -> Result<Finished, Failure> {
    let lost = || Failure::new(LOST, None);
    let mut engine = start()?;
    let mut pipe = engine.0.stdin.take().ok_or_else(lost)?;
    let output = engine.0.stdout.take().ok_or_else(lost)?;
    let (sender, messages) = mpsc::channel();
    // It ends with the engine's process, which closes the pipe.
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            let Some(message) = line.ok().and_then(|line| serde_json::from_str::<Json>(&line).ok()) else { break };
            if sender.send(message).is_err() {
                break;
            }
        }
    });
    let job = json!({
        "source": source,
        "functions": functions,
        "time": limits.time.as_millis() as u64,
        "whole": limits.whole.as_millis() as u64,
        "memory": limits.memory,
        "stack": limits.stack,
        "commands": limits.commands,
    });
    send(&mut pipe, &job).map_err(|_| lost())?;
    loop {
        let mut message = match messages.recv_timeout(TICK) {
            _ if stopped() => return Err(Failure::new(CANCELLED, None)),
            Ok(message) => message,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err(lost()),
        };
        let line = message["line"].as_u64().map(|line| line as u32);
        if let (Some(name), Some(input)) = (message["call"].as_str(), message["input"].as_str()) {
            let place = Place { line, call: message["place"].as_u64().map(|call| call as u32) };
            let answer = match host.call(name, input, place) {
                Ok(answer) => json!({ "answer": answer }),
                Err(why) => json!({ "refused": why }),
            };
            if stopped() {
                return Err(Failure::new(CANCELLED, None));
            }
            // An engine that is gone says so in the next message, or by having none.
            let _ = send(&mut pipe, &answer);
        } else if let Json::String(why) = message["failed"].take() {
            return Err(Failure::new(why, line));
        } else {
            let printed = message["printed"].as_array().into_iter().flatten().filter_map(Json::as_str);
            return Ok(Finished { printed: printed.map(str::to_owned).collect() });
        }
    }
}
