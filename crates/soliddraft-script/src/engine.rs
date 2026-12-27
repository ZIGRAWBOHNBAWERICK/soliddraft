//! Runs a stripped program in QuickJS.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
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
use crate::records::{self, Records};
use crate::steps::Names;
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

    /// The program is now in the statement on `line`, inside the statement of the program
    /// itself on `top`. A host that may end the program from outside keeps this to name it.
    fn moved(&mut self, _line: u32, _top: u32) {}
}

/// How many moves [`Reports`] passes on in full.
const REPORTED: usize = 10_000;

/// Which of a program's moves to pass on, where each costs a message. Every line is passed
/// on the first time. A program that goes on moving between the same lines is after a while
/// reported only by the statement of the program itself that it is in.
#[derive(Debug)]
pub struct Reports {
    left: usize,
    seen: Vec<bool>,
    told: u32,
}

impl Default for Reports {
    fn default() -> Self {
        Self { left: REPORTED, seen: Vec::new(), told: 0 }
    }
}

impl Reports {
    /// The line to send for a move to `line` within `top`, when there is news.
    pub fn line(&mut self, line: u32, top: u32) -> Option<u32> {
        let at = line as usize;
        if at >= self.seen.len() {
            self.seen.resize(at + 1, false);
        }
        let first = !std::mem::replace(&mut self.seen[at], true);
        let line = if first || self.left > 0 { line } else { top };
        if line == self.told {
            return None;
        }
        self.left = self.left.saturating_sub(1);
        self.told = line;
        Some(line)
    }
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

/// A loop that is turning: its line, and the program's own time when it began.
type Turning = (u32, Duration);

/// A function that is running, or the program itself.
#[derive(Default)]
struct Frame {
    id: u32,
    /// The line to come back to: the one it was entered or resumed from.
    back: u32,
    /// The loops it is in, the outer first.
    loops: Vec<Turning>,
}

/// How many functions waiting inside a loop keep their loops.
const WAITING: usize = 10_000;

/// What is running.
struct Stack {
    /// The program, then the functions entered, the innermost last.
    frames: Vec<Frame>,
    /// The loops of functions waiting at a `yield` or `await`, by function.
    waiting: HashMap<u32, Vec<Turning>>,
    entered: u32,
}

impl Default for Stack {
    fn default() -> Self {
        Self { frames: vec![Frame::default()], waiting: HashMap::new(), entered: 0 }
    }
}

impl Stack {
    fn push(&mut self, id: u32, back: u32, loops: Vec<Turning>) {
        self.frames.push(Frame { id, back, loops });
    }

    /// Takes the function `id` off, with any a failure left above it.
    fn take(&mut self, id: u32) -> Option<Frame> {
        let at = self.frames.iter().rposition(|frame| frame.id == id)?;
        self.frames.split_off(at).into_iter().next()
    }

    /// The line of the loop the time went into: the innermost that has turned for `half` or
    /// longer, and otherwise the outermost.
    fn turning(&self, own: Duration, half: Duration) -> Option<u32> {
        let loops = || self.frames.iter().flat_map(|frame| &frame.loops);
        let long = loops().rfind(|(_, since)| own.saturating_sub(*since) >= half);
        long.or_else(|| loops().next()).map(|(line, _)| *line)
    }
}

/// Counts the program's own time, the clock standing still while the host works, and keeps
/// what the program is running.
struct Clock {
    limits: Limits,
    started: Instant,
    hosted: Cell<Duration>,
    /// The line of the statement the program is in, 0 before its first, and the program's
    /// own time when it got there.
    step: Cell<(u32, Duration)>,
    stack: RefCell<Stack>,
    /// The line a value was on when it began its way out of the functions, until the next
    /// statement. An error that says no place is of that line.
    thrown: Cell<Option<u32>>,
    /// Set once a limit is passed, with the line to name. The engine then unwinds, and no
    /// `catch` holds it.
    stopped: Cell<Option<(&'static str, Option<u32>)>>,
}

/// How much of its own time a program has had when whoever can end it from outside does so.
///
/// The engine looks at the clock at every statement and stops at the program's time. The
/// outside stopper is for a program inside one step the engine cannot stop, and leaves the
/// engine as long again: a slow or busy machine can be seconds late to run the engine or to
/// hear it. It names the line the program last said it was on, see [`Host::moved`].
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
    fn new(limits: Limits, started: Instant) -> Self {
        let (hosted, step, stack, thrown) = Default::default();
        Self { limits, started, hosted, step, stack, thrown, stopped: Cell::new(None) }
    }

    fn own(&self) -> Duration {
        self.started.elapsed().saturating_sub(self.hosted.get())
    }

    fn line(&self) -> Option<u32> {
        Some(self.step.get().0).filter(|line| *line > 0)
    }

    fn stop(&self, why: &'static str, line: Option<u32>) {
        if self.stopped.get().is_none() {
            self.stopped.set(Some((why, line)));
        }
    }

    /// Whether to stop, `own` being the program's time. The line a program past its time is
    /// told is where the time went: its statement when that one step took half the time or
    /// more, and otherwise the loop it is going round, whatever that loop calls.
    fn over_at(&self, own: Duration) -> bool {
        if self.stopped.get().is_none() && own > self.limits.time {
            let half = self.limits.time / 2;
            let turning = |line| {
                let one_step = own.saturating_sub(self.step.get().1) >= half;
                let loops = self.stack.try_borrow().ok().filter(|_| !one_step);
                loops.and_then(|stack| stack.turning(own, half)).unwrap_or(line)
            };
            self.stop(TIME, self.line().map(turning));
        }
        self.stopped.get().is_some()
    }

    fn over(&self) -> bool {
        self.over_at(self.own())
    }

    fn failure(&self) -> Option<Failure> {
        let limits = &self.limits;
        let (why, line) = self.stopped.get()?;
        let message = match why {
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
}

/// Failed promises nobody handled, each with its reason. They stay in the engine's memory,
/// which the memory limit counts, and so does this list's share: a promise is larger than
/// its row here.
type Rejected = Rc<RefCell<Vec<(Persistent<Value<'static>>, Persistent<Value<'static>>)>>>;

/// Makes `part`, `size`, `version` and `print`, and keeps the functions they use, so a program that changes
/// `JSON` or `Error` does not change them.
const PRELUDE: &str = r#"((call, show, source, names, stated) => {
  const { parse, stringify } = JSON;
  const { apply } = Reflect;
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
  // A function reads as it was written, without the records.
  const toString = new Proxy(Function.prototype.toString, {
    apply: (read, self, args) => source(apply(read, self, args)),
  });
  define(Function.prototype, "toString", { value: toString, writable: true, configurable: true });
})"#;

/// Binds the records `steps` puts in the program to `names`. They are declared, not set on
/// `globalThis`, so the program's own properties are only its own.
fn records_script(names: &Names) -> String {
    let Names { at, enter, leave, suspend, resumed, resume, threw, turning, turned, .. } = names;
    format!(
        "let {at},{enter},{leave},{suspend},{resumed},{resume},{threw},{turning},{turned};
(a,i,o,s)=>(r,t,l,d)=>{{{at}=a;{enter}=i;{leave}=o;{suspend}=(f,v)=>{{s(f);return v}};{resume}=r;
{resumed}=(v,f,line)=>{{r(f);a(line);return v}};{threw}=t;{turning}=l;{turned}=d}}"
    )
}

/// The written line of the innermost frame of the program in a stack trace. A frame at a
/// record, where calls can go too deep, is its caller's.
fn line_in(stack: &str, program: &Stripped) -> Option<u32> {
    let file = format!("{FILE}:");
    let mut places = stack.split(&file).skip(1).filter_map(|frame| {
        let mut numbers = frame.split(|c: char| !c.is_ascii_digit()).map(str::parse::<u32>);
        let line = numbers.next()?.ok()?;
        Some((line, numbers.next().and_then(Result::ok).unwrap_or(1)))
    });
    let (line, column) = places.find(|(line, column)| !program.is_record(*line, *column))?;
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
/// The engine looks at the clock at each of the program's statements, not inside a built-in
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
    let calls = Rc::new(RefCell::new(Calls { host, commands: 0, printed: Vec::new(), kept: 0 }));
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
    let clock = Rc::new(Clock::new(limits, started));
    // Ends before the calls are taken back, as it holds them too.
    let _recording = records::start(Rc::new(Recorder { calls: calls.clone(), clock: clock.clone() }));
    {
        let clock = clock.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || clock.over())));
    }
    let outcome = context.with(|ctx| {
        // Reading a long program can use up its time before it starts.
        prepare(&ctx, functions, program, calls, &clock)
            .map_err(|error| clock.failure().unwrap_or_else(|| broken(error)))?;
        let mut options = EvalOptions::default();
        options.promise = true;
        options.filename = Some(FILE.into());
        let ran = ctx
            .eval_with_options::<Promise<'_>, _>(program.recorded.code.as_str(), options)
            .and_then(|main| {
                let done = main.finish::<Value<'_>>().map(|_| ());
                debug_assert!(done.is_err() || main.state() == PromiseState::Resolved);
                done
            })
            .catch(&ctx);
        let mut failed = match ran {
            Ok(()) => None,
            // An error that says no place, such as running out of memory, is of the
            // statement it left.
            Err(error) => Some(caught(error, program, &limits))
                .map(|(why, line)| (why, line.or_else(|| clock.thrown.get().or_else(|| clock.line())))),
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
        // The last step can end the program past its time.
        clock.over();
        if let Some(stopped) = clock.failure() {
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
            calls.commands += 1;
            if calls.commands > clock.limits.commands {
                clock.stop(COMMANDS, clock.line());
            } else if clock.started.elapsed() > clock.limits.whole {
                clock.stop(WHOLE, clock.line());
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
    let (call, show) = (Function::new(ctx.clone(), call)?, Function::new(ctx.clone(), show)?);
    let source = {
        let program = program.clone();
        Function::new(ctx.clone(), move |text: String| program.without_records(text))?
    };
    prelude.call::<_, ()>((call, show, source, names, version))?;
    bind(ctx, &program.names)
}

/// Keeps `clock`'s stack from the program's records, and tells the host of each line it
/// moves to.
struct Recorder<H> {
    calls: Rc<RefCell<Calls<H>>>,
    clock: Rc<Clock>,
}

impl<H: Host> Recorder<H> {
    /// The program is on `line` from `own` on.
    fn go(&self, line: u32, own: Duration) {
        if self.clock.step.replace((line, own)).0 != line {
            let top = self.clock.stack.borrow().frames.get(1).map_or(line, |frame| frame.back);
            self.calls.borrow_mut().host.moved(line, top);
        }
    }

    /// The program's own time, when it has not passed its limit. Looked at before the program
    /// moves on, so a stop names the step the time went in.
    fn check(&self) -> Option<Duration> {
        let own = self.clock.own();
        if self.clock.over_at(own) {
            return None;
        }
        self.clock.thrown.set(None);
        Some(own)
    }

    fn enter(&self, line: u32) -> Option<u32> {
        let own = self.check()?;
        let id = {
            let mut stack = self.clock.stack.borrow_mut();
            stack.entered += 1;
            let id = stack.entered;
            stack.push(id, self.clock.step.get().0, Vec::new());
            id
        };
        self.go(line, own);
        Some(id)
    }

    /// Leaving never stops the program: it is in a `finally`, whose own failure would replace
    /// the program's. A program found past its time is stopped by the engine's next look.
    fn leave(&self, id: u32, suspended: bool) {
        let own = self.clock.own();
        self.clock.over_at(own);
        let mut stack = self.clock.stack.borrow_mut();
        let Some(frame) = stack.take(id) else {
            if !suspended {
                stack.waiting.remove(&id);
            }
            return;
        };
        if suspended && !frame.loops.is_empty() && stack.waiting.len() < WAITING {
            stack.waiting.insert(id, frame.loops);
        }
        drop(stack);
        self.go(frame.back, own);
    }

    fn resume(&self, id: u32) {
        let mut stack = self.clock.stack.borrow_mut();
        if !stack.frames.iter().any(|frame| frame.id == id) {
            let loops = stack.waiting.remove(&id).unwrap_or_default();
            stack.push(id, self.clock.step.get().0, loops);
        }
    }

    fn threw(&self) {
        if self.clock.thrown.get().is_none() {
            self.clock.thrown.set(self.clock.line());
        }
    }

    fn turning(&self, line: u32) {
        let own = self.clock.own();
        if let Some(frame) = self.clock.stack.borrow_mut().frames.last_mut() {
            frame.loops.push((line, own));
        }
    }

    fn turned(&self) {
        if let Some(frame) = self.clock.stack.borrow_mut().frames.last_mut() {
            frame.loops.pop();
        }
    }
}

impl<H: Host> Records for Recorder<H> {
    fn record(&self, kind: u8, value: u32) -> Option<u32> {
        match kind {
            records::AT => self.check().map(|own| self.go(value, own))?,
            records::ENTER => return self.enter(value),
            records::LEAVE => self.leave(value, false),
            records::SUSPEND => self.leave(value, true),
            records::RESUME => self.resume(value),
            records::THREW => self.threw(),
            records::TURNING => self.turning(value),
            _ => self.turned(),
        }
        Some(0)
    }
}

/// Gives the program the functions that make its records, by `names`.
fn bind<'js>(ctx: &Ctx<'js>, names: &Names) -> rquickjs::Result<()> {
    let of = |kind| records::function(ctx, kind);
    let mut options = EvalOptions::default();
    options.filename = Some("soliddraft".into());
    let bound: Function<'js> = ctx.eval_with_options(records_script(names), options)?;
    // In two calls, as one takes no more than seven.
    let rest: Function<'js> =
        bound.call((of(records::AT)?, of(records::ENTER)?, of(records::LEAVE)?, of(records::SUSPEND)?))?;
    rest.call((of(records::RESUME)?, of(records::THREW)?, of(records::TURNING)?, of(records::TURNED)?))
}

/// The browser build's clock for the engine: microseconds since 1970.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)] // Exporting a symbol by name is all this does; the engine's C code calls it.
#[unsafe(no_mangle)]
extern "C" fn __rquickjs_host_now_us() -> f64 {
    web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0.0, |now| now.as_secs_f64() * 1e6)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steps::Recorded;

    struct Quiet;

    impl Host for Quiet {
        fn call(&mut self, _: &str, _: &str, _: Place) -> Result<String, String> {
            Ok("null".into())
        }
    }

    /// What a program prints and how it ends, with its records or without them.
    fn ran(source: &str, records: bool) -> (Vec<String>, Option<(String, Option<u32>)>) {
        let mut program = strip(source).expect(source);
        if !records {
            program.recorded = Recorded::none(&program.code);
        }
        let calls = Rc::new(RefCell::new(Calls { host: Quiet, commands: 0, printed: Vec::new(), kept: 0 }));
        let ended = execute(&Rc::new(program), &[], &calls, Limits::default(), Instant::now());
        let printed = std::mem::take(&mut calls.borrow_mut().printed);
        (printed, ended.err().map(|failure| (failure.message, failure.line)))
    }

    #[test]
    fn the_records_change_nothing_a_program_does() {
        let chain = |calls: usize| {
            format!(
                "class Path {{ n = 0; to() {{ this.n++; return this; }} }}\nconst p = new Path(){};\nprint(p.n);",
                ".to()".repeat(calls)
            )
        };
        // Longer ones are refused as nested too deeply before they run.
        let chains = [chain(150), chain(300)];
        let programs = [
            // A method keeps its object through parentheses and optional chains.
            "const o = { v: 7, m() { return this.v } };\nconst a: any = o;\nconst keep = () => 0;\nprint((a?.m)(), (a.m)(), a?.['m'](), (a?.m)?.(), a.m?.(), (a?.m)``, (a.m)());",
            "const o: any = { a: { x: 1 } };\nconst keep = () => 0;\ndelete o.a?.x;\nconst none: any = null;\nprint(JSON.stringify(o.a), delete none?.x, delete o.b?.[keep()]);",
            // Generators, with what goes in and out of them.
            "function* g() { try { const a = yield 1; print('got', a); yield; yield* [2, 3]; yield* h(); return 9 } finally { print('closed') } }\nfunction* h() { for (let i = 0; i < 2; i++) yield i }\nconst it = g();\nprint(it.next().value, it.next('x').value, [...it]);\nconst [first] = g(); print(first);\nconst j = g(); j.next(); print(j.return(5));\nconst k = g(); k.next(); try { k.throw(new Error('in')) } catch (e) { print((e as Error).message) }\nfor (const v of h()) print(v);",
            // Getters and setters, default values, class fields, static blocks, private parts and super.
            "const one = () => 1;\nclass A { #n = one(); static s = one(); static t = 0; static { A.t = one() } get n() { return this.#n } set n(v) { this.#n = v } #twice() { return this.#n * 2 } more(by = one(), { z = one() } = {}) { return this.#twice() + by + z } }\nclass B extends A { constructor(public k = one()) { super(); this.n = 4 } more() { return super.more(2) } }\nconst b = new B();\nprint(b.n, b.k, b.more(), A.s, A.t, ((x, y = x + one()) => y)(1));\nfunction f(a, ...rest) { return [arguments.length, rest.length, new.target === f] }\nprint(f(1, 2, 3), new f(1).length);",
            // Async functions and what they wait for, failures included.
            "async function f(x: number) { await null; try { await Promise.reject(new Error('no ' + x)) } catch (e) { return (await e).message } finally { await 0 } }\nconst g = async (x) => (await f(x)) + '!';\nasync function h() { for await (const v of [1, 2]) print(await g(v)); return (await g(3)).length }\nprint(await h(), (await Promise.all([g(4), g(5)])).join());",
            "async function f() { await null; throw 'bad' }\nf();",
            "const f = async () => { await null; throw new Error('lost') };\nawait f();",
            // Labels, and bodies that are one statement.
            "let s = ''; const k = () => 1;\nouter: for (const i of [0, 1, 2]) for (;;) { if (i === 1) continue outer; else if (i) break outer; break }\nblock: { if (k()) break block; s += 'no' }\nlet n = 0; do n += k(); while (n < 3); while (n < 5) n += k(); for (; n < 7;) n += k(); if (n) s += n; else s += k();\nfor (const x in { a: 1 }) s += x;\nswitch (s) { case '7a': s += k(); case 'b': s += '.'; break; default: s += '?' }\nprint(s);",
            // A function declared twice, which a function's body may and a block may not.
            "function f() { function h() { return 1 } function h() { return 2 } return h() }\nprint(f());",
            // A function reads as it was written.
            "const k = () => 1;\nfunction f(a) { for (const x of [a]) { if (x) return k(); } throw 'x' }\nconst o = { m() { return k() }, get v() { return k() }, async *w() { yield k() } };\nclass C { static m() { return k() } x = k() }\nprint(String(f), f.toString(), `${o.m}`, '' + C, C.m.toString(), (x => f(x)).toString(), String(async x => { await k(x) }), String(o.w));\nprint(String(Object.getOwnPropertyDescriptor(o, 'v').get), String(Math.max), Object.getOwnPropertyNames(globalThis).join());",
            // Errors keep their place, thrown values included.
            "const k = () => 1;\nfunction f() {\n  k();\n  throw 'deep';\n}\nk();\nf();",
            "const k = () => 1;\nfunction f(o) {\n  return o.a.b + k();\n}\nf({});",
            "function f() { return f() + 1 }\nf();",
        ];
        for source in programs.into_iter().chain(chains.iter().map(String::as_str)) {
            let ((printed, ended), plain) = (ran(source, true), ran(source, false));
            // Without records the engine knows no line for a thrown value; where it does know
            // one, the records must not change it.
            let ended =
                ended.map(|(why, line)| (why, line.filter(|_| plain.1.as_ref().is_some_and(|e| e.1.is_some()))));
            assert_eq!((printed, ended), plain, "{source}");
        }
        assert_eq!(
            ran("const k = () => 1;\nfunction f() {\n  k();\n  throw 'deep';\n}\nk();\nf();", true).1.unwrap().1,
            Some(4)
        );
        assert_eq!(ran(programs[0], true).0, ["7 7 7 7 7 7 7"]);
        assert_eq!(ran(&chains[1], true).0, ["300"]);
    }

    #[test]
    fn a_long_run_of_moves_is_reported_by_its_own_statement() {
        let mut reports = Reports::default();
        let said: Vec<u32> = (0..100_000).filter_map(|turn| reports.line(2 + turn % 3, 1)).collect();
        assert_eq!((said.len(), said.last()), (REPORTED + 1, Some(&1)));
        // A line not seen before is still said.
        assert_eq!(reports.line(9, 8), Some(9));
        assert_eq!(reports.line(3, 8), Some(8));
    }
}
