//! What a program can and cannot do in the sandbox.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use soliddraft_script::{CANCELLED, Failure, Finished, Host, Limits, Place, edit, engine, process};

/// Adds numbers, and keeps the calls it got with their lines.
#[derive(Default)]
struct Adder(Vec<(Value, Option<u32>)>, Vec<Option<u32>>);

impl Host for Adder {
    fn call(&mut self, name: &str, input: &str, place: Place) -> Result<String, String> {
        let input: Value = serde_json::from_str(input).unwrap();
        self.0.push((input.clone(), place.line));
        self.1.push(place.call);
        match (name, input["a"].as_f64(), input["b"].as_f64()) {
            ("add", Some(a), Some(b)) => Ok(json!({ "sum": a + b }).to_string()),
            _ => Err("add needs two numbers".into()),
        }
    }
}

fn limits() -> Limits {
    Limits { time: Duration::from_secs(2), ..Limits::default() }
}

/// Runs it in a process of its own, as the app does.
fn try_run(source: &str) -> (Result<Finished, Failure>, Adder) {
    process::use_engine(env!("CARGO_BIN_EXE_soliddraft-script-engine"));
    process::run(source, &["add"], Adder::default(), limits(), &|| false)
}

fn refusal(source: &str) -> (String, Option<u32>) {
    let failure = try_run(source).0.expect_err(source);
    (failure.message, failure.line)
}

#[test]
fn a_typed_program_calls_the_host_and_prints() {
    let (done, host) = try_run(
        "type Pair = { a: number; b: number };\n\nconst pairs: Pair[] = [1, 2, 3].map((n) => ({ a: n, b: n }));\nlet total: number = 0;\nfor (const pair of pairs) {\n  total += part.add(pair).sum as number;\n}\nprint('total', total, { ok: true });\n",
    );
    assert_eq!(done.unwrap().printed, ["total 12 {\"ok\":true}"]);
    assert_eq!(host.0.len(), 3);
    assert!(host.0.iter().all(|(_, line)| *line == Some(6)), "{:?}", host.0);
}

#[test]
fn an_async_program_runs_to_its_end() {
    let (done, host) = try_run(
        "async function main() {\n  await null;\n  part.add({ a: 1, b: 2 });\n}\nmain();\nconst x = await 3;\nprint(x);",
    );
    assert_eq!(done.unwrap().printed, ["3"]);
    assert_eq!(host.0.len(), 1);
    let (message, line) = refusal("async function main() {\n  await null;\n  part.add({ a: 1 });\n}\nmain();");
    assert_eq!((message.as_str(), line), ("add needs two numbers", Some(3)));
}

#[test]
fn failures_say_why_and_where() {
    let (message, line) = refusal("interface A {\n  x: number;\n}\n\npart.add({ a: 1 });\n");
    assert_eq!((message.as_str(), line), ("add needs two numbers", Some(5)));
    let (message, line) = refusal("\npart.subtract({});\n");
    assert_eq!((message.as_str(), line), ("There is no part.subtract function.", Some(2)));
    let (message, line) = refusal("const a = 1;\nthrow new Error('The wall is too thin.');");
    assert_eq!((message.as_str(), line), ("The wall is too thin.", Some(2)));
    let (_, line) = refusal("const pair = { a: 1 };\n\npart.add({\n  ...pair,\n  c: Math.max(\n    1,\n  ),\n});");
    assert_eq!(line, Some(3));
    let caught = try_run("try { part.add({}); } catch (e) { print((e as Error).message); }").0.unwrap();
    assert_eq!(caught.printed, ["add needs two numbers"]);
}

#[test]
fn an_endless_loop_stops() {
    let started = Instant::now();
    let (message, line) = refusal("// Counts.\nlet n = 0;\nwhile (true) {\n  n += 1;\n}\n");
    assert!(message.contains("ran for more than 2 seconds"), "{message}");
    assert!(line.is_some_and(|l| l == 3), "{line:?}");
    // Catching does not keep it going.
    let (message, _) = refusal("for (;;) { try { for (;;) {} } catch {} }");
    assert!(message.contains("ran for more than 2 seconds"), "{message}");
    assert!(started.elapsed() < Duration::from_secs(20));
    let (message, line) = refusal("for (;;) part.add({ a: 1, b: 1 });");
    assert!(message.contains("2000 commands"), "{message}");
    assert_eq!(line, Some(1));
}

#[test]
fn memory_and_depth_are_limited() {
    for source in [
        "const kept: string[] = [];\nfor (;;) kept.push('x'.repeat(100000) + kept.length);\n",
        "let text = 'xxxxxxxxxxxxxxxx';\nfor (;;) text = text + text + 'y';\n",
        "const kept: number[][] = [];\nfor (;;) kept.push(new Array(10000).fill(1));\n",
    ] {
        let (message, line) = refusal(source);
        assert!(message.contains("64 MB of memory") || message.contains("string"), "{message}");
        assert_eq!(line, Some(2), "{message}");
    }
    let (message, line) = refusal("function deep(n: number): number {\n  return deep(n + 1) + 1;\n}\ndeep(0);\n");
    assert!(message.contains("kept calling itself"), "{message}");
    assert_eq!(line, Some(2));
}

#[test]
fn there_is_no_network_and_no_file() {
    let (message, line) = refusal("\nfetch('https://example.com');");
    assert_eq!((message.as_str(), line), ("A script can't use the network, so there is no `fetch`.", Some(2)));
    let (message, line) = refusal("\nconst fs = require('fs');");
    assert_eq!((message.as_str(), line), ("A script can't read or write files, so there is no `require`.", Some(2)));
    let (message, line) = refusal("\nconst fs = await import('node:fs');");
    assert!(message.contains("can't load other files"), "{message}");
    assert_eq!(line, Some(2));
    let found = try_run(
        "const outside = ['fetch', 'XMLHttpRequest', 'WebSocket', 'Worker', 'require', 'process', 'std', 'os', 'scriptArgs', 'setTimeout', 'navigator', 'location', 'document', 'window', 'File'];\nprint(outside.filter((name) => name in globalThis).length);\nprint(eval('typeof std + typeof os + typeof scriptArgs'));\n",
    );
    assert_eq!(found.0.unwrap().printed, ["0", "undefinedundefinedundefined"]);
    // Dynamic code gets no loader either.
    let (message, _) = refusal("await eval(\"import('node:fs')\");");
    assert!(!message.is_empty());
}

#[test]
fn nothing_outlasts_the_time_limit() {
    for source in [
        "for (;;) { new Promise(() => { for (;;) {} }); }",
        "async function a() { for (;;) {} }\nfor (;;) a();",
        "Array.prototype.sort.call({ length: 2 ** 53 - 1 });",
        "new Array(4294967295).sort();",
        "new Array(4294967295).join('');",
        "new Array(4294967295).flat();",
        "[].concat(new Array(4294967295));",
        "'a'.repeat(3e7).indexOf('a'.repeat(1.5e7) + 'b');",
        "let n = 0;\nfor (let i = 0; i < 2000; i++) { n += 'a'.repeat(20000000).indexOf('b'); }",
        "const big = 3n ** 300000n;\nfor (let i = 0; i < 20000; i++) { big * big; }",
    ] {
        let started = Instant::now();
        let (message, _) = refusal(source);
        assert!(message.contains("ran for more than 2 seconds"), "{source}: {message}");
        assert!(started.elapsed() < Duration::from_secs(6), "{source}: {:?}", started.elapsed());
    }
}

#[test]
fn a_stop_names_the_line_the_time_went_in() {
    for (source, line) in [
        // Slow steps in a loop, which the engine's own count of steps is slow to stop.
        (
            "part.add({ a: 1, b: 1 });\nconst data = new Array(1000000).fill(1);\nwhile (true) {\n  data.indexOf(2);\n}",
            3,
        ),
        // A built-in that never ends, after a command and in a function.
        ("part.add({ a: 1, b: 1 });\n\nnew Array(4294967295).sort();", 3),
        ("function slow() {\n  new Array(4294967295).sort();\n}\npart.add({ a: 1, b: 1 });\nslow();", 2),
        // After code of the program's own has run elsewhere, back in the line that called it.
        (
            "const same = (n: number) =>\n  Math.abs(n);\nconst list = new Array(4294967295);\nlist.fill(0, 0, [1].map(same)[0]).sort();",
            4,
        ),
        // A loop that never ends is named whatever it calls or turns inside.
        (
            "let total = 0;\nfunction bump(n: number) {\n  total += n;\n  total -= 1;\n  total += 1;\n}\nwhile (true) {\n  bump(1);\n}",
            7,
        ),
        ("let x = 0;\nwhile (true) {\n  for (let i = 0; i < 10; i++) {\n    x += i;\n  }\n}", 2),
        ("let x = 0;\nfor (let i = 0; i < 10; i++) {\n  while (true) {\n    x += i;\n  }\n}", 3),
        // Not by a line that has finished: a getter, a default value, a generator or an async
        // function that is waiting.
        ("const big = new Array(4294967295);\nconst o = {\n  get list() { return big; },\n};\no.list.sort();", 5),
        (
            "function make() {\n  return new Array(4294967295);\n}\nfunction f(x = make().sort()) {}\nconst a = 1;\nf();",
            6,
        ),
        (
            "function* some() {\n  while (true) yield 1;\n}\nconst it = some();\nit.next();\nnew Array(4294967295).sort();",
            6,
        ),
        ("async function wait() {\n  await null;\n}\nwait();\nnew Array(4294967295).sort();", 5),
    ] {
        let (message, at) = refusal(source);
        assert!(message.contains("ran for more than 2 seconds"), "{source}: {message}");
        assert_eq!(at, Some(line), "{source}");
    }
}

#[test]
fn a_run_that_ends_past_its_time_did_not_end_cleanly() {
    // One slow step, which the engine's own clock never looks into.
    let source = "'a'.repeat(3e7).lastIndexOf('b' + 'a'.repeat(300));";
    let tight = Limits { time: Duration::from_millis(1), ..limits() };
    let (ran, _) = engine::run(source, &["add"], Adder::default(), tight);
    assert!(ran.unwrap_err().message.contains("ran for more than"));
}

#[test]
fn a_run_is_cancelled_wherever_it_is() {
    process::use_engine(env!("CARGO_BIN_EXE_soliddraft-script-engine"));
    let started = Instant::now();
    let source = "part.add({ a: 1, b: 1 });\nnew Array(4294967295).sort();";
    let (ran, host) = process::run(source, &["add"], Adder::default(), Limits::default(), &|| {
        started.elapsed() > Duration::from_millis(700)
    });
    assert_eq!(ran.unwrap_err().message, CANCELLED);
    assert_eq!(host.0.len(), 1);
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
}

#[test]
fn each_command_knows_which_call_of_the_program_it_is() {
    let source = "type N = number; /* é */ const a: N = 1; part.add({ a, b: 10 }); part.add({ a, b: 11 });
const twice = (b: N) => part.add({ a: part.add({ a, b }).sum, b: 12 });
[20, 21].forEach((b) => twice(b));
";
    let (ran, host) = try_run(source);
    ran.unwrap();
    let calls = edit::outline(source).unwrap().calls;
    let written = |b: &str| {
        let at = calls.iter().rposition(|call| call.name == "add" && source[call.range.clone()].contains(b)).unwrap();
        Some(at as u32)
    };
    let (outer, inner) = (written("b: 12"), written("{ a, b }"));
    assert_eq!(host.1, [written("b: 10"), written("b: 11"), inner, outer, inner, outer]);
    // A function handed on says no place, and takes nothing it is given for one.
    let (ran, host) = try_run("[{ a: 1, b: 2 }].forEach(part.add);");
    ran.unwrap();
    assert_eq!(host.1, [None]);
    let (ran, host) = try_run("for (const b of [1, 2]) { part.add({ a: 1, b }); }\npart.add({ a: 1, b: 3 });");
    ran.unwrap();
    assert_eq!(host.1, [Some(0), Some(0), Some(1)]);
}

#[test]
fn the_commands_own_time_does_not_count() {
    struct Slow;
    impl Host for Slow {
        fn call(&mut self, _: &str, _: &str, _: Place) -> Result<String, String> {
            std::thread::sleep(Duration::from_millis(900));
            Ok("null".into())
        }
    }
    process::use_engine(env!("CARGO_BIN_EXE_soliddraft-script-engine"));
    let source = "for (let i = 0; i < 4; i++) part.add({});\nprint('done');";
    assert_eq!(process::run(source, &["add"], Slow, limits(), &|| false).0.unwrap().printed, ["done"]);
}

#[test]
fn deep_programs_are_refused_and_do_not_bring_the_app_down() {
    for source in [
        format!("const a = {}1{};", "(".repeat(2000), ")".repeat(2000)),
        format!("const x = 0;\n{};", "if (x) {} else ".repeat(2000)),
        format!("const a = {}1;", "1+".repeat(8000)),
        format!("const a = {}1{};", "(".repeat(100_000), ")".repeat(100_000)),
    ] {
        assert!(refusal(&source).0.contains("nested too deeply"), "{}", &source[..40]);
    }
    // Up to the limit it runs, or the engine says why not.
    for (open, close) in [("[", "]"), ("(", ")"), ("() => (", ")"), ("- ", ""), ("1 + ", "")] {
        for levels in [40, 200] {
            let source = format!("const a = {}1{};\nprint('ok');", open.repeat(levels), close.repeat(levels));
            match try_run(&source).0 {
                Ok(done) => assert_eq!(done.printed, ["ok"]),
                Err(failure) => assert!(levels > 40, "{open}: {failure}"),
            }
        }
    }
}

#[test]
fn failed_promises_count_as_memory() {
    process::use_engine(env!("CARGO_BIN_EXE_soliddraft-script-engine"));
    // Time enough to fill the memory on a slow machine.
    let patient = Limits { time: Duration::from_secs(60), ..limits() };
    let source = "for (;;) Promise.reject(1);";
    let (ran, _) = process::run(source, &["add"], Adder::default(), patient, &|| false);
    let message = ran.unwrap_err().message;
    assert!(message.contains("64 MB of memory"), "{message}");
    // One that is handled later is no failure, and one that is not still is.
    let (done, _) = try_run(
        "const p = Promise.reject(new Error('late'));\nawait null;\ntry { await p; } catch { print('caught'); }",
    );
    assert_eq!(done.unwrap().printed, ["caught"]);
    assert_eq!(refusal("\nPromise.reject(new Error('Too thin.'));"), ("Too thin.".into(), Some(2)));
}
