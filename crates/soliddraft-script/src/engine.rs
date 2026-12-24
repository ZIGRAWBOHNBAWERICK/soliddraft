//! Runs a stripped program in QuickJS.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use rquickjs::allocator::RustAllocator;
use rquickjs::context::EvalOptions;
use rquickjs::function::Opt;
use rquickjs::promise::PromiseState;
use rquickjs::{
    CatchResultExt, CaughtError, Coerced, Context, Ctx, Error, Function, Persistent, Promise, Runtime, Value,
};
use serde_json::json;
use web_time::Instant;

use crate::Failure;
use crate::strip::{FILE, PLAIN_SIZE, Stripped, strip};

/// Where in the program a call stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// The line it begins on, from 1.
    pub line: Option<u32>,
    /// Which call it is, counted as [`crate::edit::outline`] counts them.
    pub call: Option<u32>,
}

/// What answers the program's calls. A run owns its host, so the host works on a copy
/// of whatever it changes and the caller decides what to keep.
pub trait Host {
    /// Runs `part.<name>(input)`, called at `place` in the program. The input and the answer
    /// are JSON text, so a number passes through as it was written. An error is thrown at
    /// that call, where the program may catch it.
    fn call(&mut self, name: &str, input: &str, place: Place) -> Result<String, String>;
}

/// What stops a program that does too much.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The program's own time. The host's commands do not count.
    pub time: Duration,
    /// Time in all, commands included, looked at before each command.
    pub whole: Duration,
    /// Memory, in bytes.
    pub memory: usize,
    /// How deep calls go, in bytes of stack.
    pub stack: usize,
    /// How many commands it runs.
    pub commands: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            time: Duration::from_secs(5),
            whole: Duration::from_secs(300),
            memory: 64 * 1024 * 1024,
            stack: 256 * 1024,
            commands: 2_000,
        }
    }
}

/// A program that ran to its end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Finished {
    /// What it printed, one entry for each `print`.
    pub printed: Vec<String>,
}

/// How much `print` keeps, in bytes.
const MAX_PRINTED: usize = 16 * 1024;

/// Counts the program's own time: the clock stands still while the host works.
struct Clock {
    limits: Limits,
    started: Instant,
    hosted: Cell<Duration>,
    /// Set once a limit is passed. The engine then unwinds, and no `catch` holds it.
    stopped: Cell<Option<&'static str>>,
}

/// How much of its own time a program has had when whoever can end it from outside does so.
///
/// The engine stops at the program's time and names its line. The outside stopper cannot
/// know the line, so it is for a program the engine cannot stop, and leaves the engine as
/// long again: a slow or busy machine can be seconds late to run the engine or to hear it.
pub fn backstop(limits: &Limits) -> Duration {
    limits.time * 2
}

/// What a program that ran past its own time is told.
pub fn overtime(limits: &Limits) -> String {
    format!(
        "The script was stopped because it ran for more than {} seconds. Check for a loop that never ends.",
        limits.time.as_secs()
    )
}

const TIME: &str = "time";
const WHOLE: &str = "whole";
const COMMANDS: &str = "commands";

impl Clock {
    fn over(&self) -> bool {
        if self.stopped.get().is_none() && self.started.elapsed().saturating_sub(self.hosted.get()) > self.limits.time {
            self.stopped.set(Some(TIME));
        }
        self.stopped.get().is_some()
    }

    fn failure(&self, line: Option<u32>) -> Option<Failure> {
        let limits = &self.limits;
        let message = match self.stopped.get()? {
            TIME => overtime(limits),
            WHOLE => format!(
                "The script was stopped because its commands took more than {} seconds in all.",
                limits.whole.as_secs()
            ),
            _ => format!("The script was stopped because it ran more than {} commands.", limits.commands),
        };
        Some(Failure::new(message, line))
    }
}

/// Runs the host's functions for the program and keeps what the program says.
struct Calls<H> {
    host: H,
    commands: usize,
    printed: Vec<String>,
    kept: usize,
    /// The line of the last command, for a stop that names no line.
    last: Option<u32>,
}

/// Failed promises nobody handled, each with its reason. They stay in the engine's memory,
/// which the memory limit counts, and so does this list's share: a promise is larger than
/// its row here.
type Rejected = Rc<RefCell<Vec<(Persistent<Value<'static>>, Persistent<Value<'static>>)>>>;

/// Makes `part`, `size`, `version` and `print`, and keeps the functions they use, so a program that changes
/// `JSON` or `Error` does not change them.
const PRELUDE: &str = r#"((call, show, names, stated) => {
  const { parse, stringify } = JSON;
  const Fail = Error;
  const define = Object.defineProperty;
  const finite = Number.isFinite;
  const functions = Object.create(null);
  for (const name of parse(names)) {
    functions[name] = (input, tag) => {
      const at = new Fail().stack;
      const given = stringify(input === undefined ? {} : input) ?? "null";
      const answer = parse(typeof tag === "string" ? call(name, given, at, tag) : call(name, given, at));
      if (answer[0] === null) return answer[1];
      const error = new Fail(answer[0]);
      define(error, "scriptLine", { value: answer[1] });
      throw error;
    };
  }
  const size = functions.size;
  delete functions.size;
  Object.freeze(functions);
  const part = new Proxy(functions, {
    get(target, name) {
      if (typeof name === "symbol" || name in target) return target[name];
      throw new Fail("There is no part." + name + " function.");
    },
  });
  const text = (value) => {
    if (typeof value === "string") return value;
    try { return stringify(value) ?? String(value); } catch { return String(value); }
  };
  const print = (...values) => show(values.map(text).join(" "));
  const fixed = (name, value) => define(globalThis, name, { value, enumerable: true });
  let versions = stated < 0 ? 0 : 1;
  const version = (number) => {
    if (versions-- > 0 && number === stated) return;
    throw new Fail("Put version(1) on the script's first line, by itself.");
  };
  const bounded = (name, value, limits, tag) => {
    for (const end of ["min", "max"]) {
      // Written out as JSON, these would be no limit at all.
      if (typeof limits?.[end] === "number" && !finite(limits[end])) {
        throw new Fail("The " + end + " of a size must be a number. Leave it out for no limit.");
      }
    }
    return size({ ...limits, name, value }, tag);
  };
  if (size) fixed("size", bounded);
  fixed("version", version);
  fixed("part", part);
  fixed("print", print);
  fixed("console", Object.freeze({ log: print }));
})"#;

/// The written line of the innermost frame of the program in a stack trace.
fn line_in(stack: &str, program: &Stripped) -> Option<u32> {
    let frame = stack.split(&format!("{FILE}:")).nth(1)?;
    let mut numbers = frame.split(|c: char| !c.is_ascii_digit()).map(str::parse::<u32>);
    let line = numbers.next()?.ok()?;
    let column = numbers.next().and_then(Result::ok).unwrap_or(1);
    program.written_line(line, column)
}

/// The engine's own words, in words for the person who wrote the program.
fn plainly(name: &str, message: &str, limits: &Limits) -> String {
    let lower = message.to_ascii_lowercase();
    if lower.contains("out of memory") {
        return format!(
            "The script was stopped because it used more than {} MB of memory.",
            limits.memory / (1024 * 1024)
        );
    }
    if lower.contains("call stack") || lower.contains("stack overflow") {
        return "The script was stopped because a function kept calling itself.".into();
    }
    if name == "ReferenceError"
        && let Some(missing) = message.strip_suffix(" is not defined")
    {
        let missing = missing.trim_matches(['\'', '"']);
        return match missing {
            "fetch" | "XMLHttpRequest" | "WebSocket" | "EventSource" | "Request" | "navigator" => {
                format!("A script can't use the network, so there is no `{missing}`.")
            }
            "require" | "process" | "Deno" | "Bun" | "module" | "fs" | "File" | "FileReader" | "localStorage"
            | "indexedDB" => {
                format!("A script can't read or write files, so there is no `{missing}`.")
            }
            "setTimeout" | "setInterval" | "requestAnimationFrame" => {
                format!("A script has no timers, so there is no `{missing}`. Its steps run in order.")
            }
            _ => format!("`{missing}` is not defined."),
        };
    }
    if message == "not a function" {
        return "What is called here is not a function.".into();
    }
    message.to_owned()
}

/// What a thrown value says and where it was thrown.
fn thrown(value: &Value<'_>, program: &Stripped, limits: &Limits) -> (String, Option<u32>) {
    // With no memory left even for an error, the engine throws null.
    if value.is_null() {
        let memory = limits.memory / (1024 * 1024);
        let why = format!("The script was stopped because it used more than {memory} MB of memory, or it threw null.");
        return (why, None);
    }
    let Some(error) = value.as_object().filter(|object| object.is_error()) else {
        let text = value.get::<Coerced<String>>().map_or_else(|_| "an unreadable value".into(), |text| text.0);
        return (format!("The script threw {text}."), None);
    };
    let field = |name: &str| error.get::<_, Option<Coerced<String>>>(name).ok().flatten().map(|text| text.0);
    // A failed command knows the line its call begins on.
    let called = error.get::<_, Option<u32>>("scriptLine").ok().flatten();
    let line = called.or_else(|| field("stack").and_then(|stack| line_in(&stack, program)));
    (plainly(&field("name").unwrap_or_default(), &field("message").unwrap_or_default(), limits), line)
}

fn caught(error: CaughtError<'_>, program: &Stripped, limits: &Limits) -> (String, Option<u32>) {
    match error {
        CaughtError::Exception(error) => thrown(error.as_object().as_value(), program, limits),
        CaughtError::Value(value) => thrown(&value, program, limits),
        CaughtError::Error(Error::Allocation) => (plainly("", "out of memory", limits), None),
        CaughtError::Error(Error::WouldBlock) => ("The script waits for something that never happens.".into(), None),
        CaughtError::Error(error) => (format!("The script stopped: {error}."), None),
    }
}

/// Runs `source`, a TypeScript program, with `functions` on `part`. The host comes back
/// whichever way the run ended.
///
/// The engine looks at the clock between the program's own steps, not inside a built-in
/// function, so a program can hold this thread for good. A caller that must go on runs it
/// where it can be stopped from outside: [`crate::process`] on the desktop, a worker in the
/// browser.
pub fn run<H: Host + 'static>(
    source: &str,
    functions: &[&str],
    host: H,
    limits: Limits,
) -> (Result<Finished, Failure>, H) {
    let started = Instant::now();
    let program = match strip(source) {
        Ok(program) => Rc::new(program),
        Err(refused) => return (Err(refused), host),
    };
    let calls = Rc::new(RefCell::new(Calls { host, commands: 0, printed: Vec::new(), kept: 0, last: None }));
    let result = execute(&program, functions, &calls, limits, started);
    // The engine and its closures are gone, so this is the last handle.
    let calls = Rc::try_unwrap(calls).unwrap_or_else(|_| unreachable!("the engine is dropped")).into_inner();
    (result.map(|()| Finished { printed: calls.printed }), calls.host)
}

fn execute<H: Host + 'static>(
    program: &Rc<Stripped>,
    functions: &[&str],
    calls: &Rc<RefCell<Calls<H>>>,
    limits: Limits,
    started: Instant,
) -> Result<(), Failure> {
    let broken = |error: Error| Failure::new(format!("The script could not start: {error}."), None);
    // The browser build's C library does not know the size of a block, so with it the memory
    // limit counts nothing. Rust's allocator keeps sizes everywhere.
    let runtime = Runtime::new_with_alloc(RustAllocator).map_err(broken)?;
    runtime.set_memory_limit(limits.memory);
    runtime.set_max_stack_size(limits.stack);
    let context = Context::full(&runtime).map_err(broken)?;
    let rejected = Rejected::default();
    {
        let rejected = rejected.clone();
        runtime.set_host_promise_rejection_tracker(Some(Box::new(move |ctx, promise, reason, handled| {
            let mut open = rejected.borrow_mut();
            if !handled {
                open.push((Persistent::save(&ctx, promise), Persistent::save(&ctx, reason)));
                return;
            }
            // Most are handled soon after they fail.
            let is_it = |saved: &Persistent<Value<'static>>| saved.clone().restore(&ctx).is_ok_and(|p| p == promise);
            if let Some(i) = open.iter().rposition(|(saved, _)| is_it(saved)) {
                open.remove(i);
            }
        })));
    }
    let clock = Rc::new(Clock { limits, started, hosted: Cell::new(Duration::ZERO), stopped: Cell::new(None) });
    {
        let clock = clock.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || clock.over())));
    }
    let outcome = context.with(|ctx| {
        // Reading a long program can use up its time before it starts.
        prepare(&ctx, functions, program, calls, &clock)
            .map_err(|error| clock.failure(None).unwrap_or_else(|| broken(error)))?;
        let mut options = EvalOptions::default();
        options.promise = true;
        options.filename = Some(FILE.into());
        let ran = ctx
            .eval_with_options::<Promise<'_>, _>(program.code.as_str(), options)
            .and_then(|main| {
                let done = main.finish::<Value<'_>>().map(|_| ());
                debug_assert!(done.is_err() || main.state() == PromiseState::Resolved);
                done
            })
            .catch(&ctx);
        let last = calls.borrow().last;
        let mut failed = match ran {
            Ok(()) => None,
            Err(error) => Some(caught(error, program, &limits)),
        };
        // What was started without `await` still runs before the script counts as done.
        while clock.stopped.get().is_none() {
            match ctx.drain_jobs() {
                Ok(()) => break,
                Err(_) if failed.is_some() => break,
                Err(_) => {}
            }
        }
        // Nothing of the program is left to run, and its values must go before the engine does.
        let mut unhandled = std::mem::take(&mut *rejected.borrow_mut()).into_iter();
        if let Some(reason) = unhandled.next().filter(|_| failed.is_none()).and_then(|(_, r)| r.restore(&ctx).ok()) {
            failed = Some(thrown(&reason, program, &limits));
        }
        drop(unhandled);
        rejected.borrow_mut().clear();
        // The engine asks for the time only now and then, so a short program of slow steps
        // can end past its time without having been stopped.
        clock.over();
        let line = failed.as_ref().and_then(|(_, line)| *line).or(last);
        if let Some(stopped) = clock.failure(line.map(|line| program.running_line(line))) {
            return Err(stopped);
        }
        match failed {
            Some((message, line)) => Err(Failure::new(message, line)),
            None => Ok(()),
        }
    });
    runtime.set_host_promise_rejection_tracker(None);
    runtime.set_interrupt_handler(None);
    outcome
}

/// Puts `part` and `print` in the program's reach.
fn prepare<'js, H: Host + 'static>(
    ctx: &Ctx<'js>,
    functions: &[&str],
    program: &Rc<Stripped>,
    calls: &Rc<RefCell<Calls<H>>>,
    clock: &Rc<Clock>,
) -> rquickjs::Result<()> {
    let call = {
        let (program, calls, clock) = (program.clone(), calls.clone(), clock.clone());
        move |name: String, input: String, stack: String, tag: Opt<String>| -> String {
            let place = program.place(&name, tag.0.as_deref(), line_in(&stack, &program));
            let line = place.line;
            let mut calls = calls.borrow_mut();
            calls.last = line.or(calls.last);
            calls.commands += 1;
            if calls.commands > clock.limits.commands {
                clock.stopped.set(Some(COMMANDS));
            } else if clock.started.elapsed() > clock.limits.whole {
                clock.stopped.set(Some(WHOLE));
            }
            if clock.stopped.get().is_some() {
                return json!(["The script was stopped."]).to_string();
            }
            if name == "size" && !program.is_rewritable(place) {
                return json!([PLAIN_SIZE, line]).to_string();
            }
            let began = Instant::now();
            let answer = calls.host.call(&name, &input, place);
            clock.hosted.set(clock.hosted.get() + began.elapsed());
            match answer {
                Ok(answer) => format!("[null,{answer}]"),
                Err(why) => json!([why, line]).to_string(),
            }
        }
    };
    let show = {
        let calls = calls.clone();
        move |text: String| {
            let mut calls = calls.borrow_mut();
            if calls.kept >= MAX_PRINTED {
                return;
            }
            calls.kept += text.len();
            if calls.kept >= MAX_PRINTED {
                calls.printed.push("(the script printed more, which is left out)".into());
            } else {
                calls.printed.push(text);
            }
        }
    };
    let mut options = EvalOptions::default();
    options.filename = Some("soliddraft".into());
    let prelude: Function<'js> = ctx.eval_with_options(PRELUDE, options)?;
    let names = json!(functions).to_string();
    let version = program.version.map_or(-1.0, |version| version as f64);
    prelude.call((Function::new(ctx.clone(), call)?, Function::new(ctx.clone(), show)?, names, version))
}

/// The browser build's clock for the engine: microseconds since 1970.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)] // Exporting a symbol by name is all this does; the engine's C code calls it.
#[unsafe(no_mangle)]
extern "C" fn __rquickjs_host_now_us() -> f64 {
    web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0.0, |now| now.as_secs_f64() * 1e6)
}
