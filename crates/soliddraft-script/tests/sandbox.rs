//! What a program can and cannot do in the sandbox.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use soliddraft_script::{Failure, Finished, Host, Limits, run};

/// Adds numbers, and keeps the calls it got with their lines.
#[derive(Default)]
struct Adder(Vec<(Value, Option<u32>)>);

impl Host for Adder {
    fn call(&mut self, name: &str, input: Value, line: Option<u32>) -> Result<Value, String> {
        self.0.push((input.clone(), line));
        match (name, input["a"].as_f64(), input["b"].as_f64()) {
            ("add", Some(a), Some(b)) => Ok(json!({ "sum": a + b })),
            _ => Err("add needs two numbers".into()),
        }
    }
}

fn try_run(source: &str) -> (Result<Finished, Failure>, Adder) {
    run(source, &["add"], Adder::default(), Limits { time: Duration::from_secs(2), ..Limits::default() })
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
    let (_, line) =
        refusal("const pair = { a: 1 };\n\npart.add({\n  ...pair,\n  c: part.add({ a: 1, b: 2 }).sum,\n});");
    assert_eq!(line, Some(3));
    let caught = try_run("try { part.add({}); } catch (e) { print((e as Error).message); }").0.unwrap();
    assert_eq!(caught.printed, ["add needs two numbers"]);
}

#[test]
fn an_endless_loop_stops() {
    let started = Instant::now();
    let (message, line) = refusal("let n = 0;\nwhile (true) {\n  n += 1;\n}\n");
    assert!(message.contains("ran for more than 2 seconds"), "{message}");
    assert!(line.is_some_and(|l| (2..=3).contains(&l)), "{line:?}");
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
