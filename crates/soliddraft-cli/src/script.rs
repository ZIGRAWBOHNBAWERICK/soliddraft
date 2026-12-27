//! `soliddraft script`: runs a TypeScript program on a part, and writes the declarations
//! of what a script can call.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::Document;
use soliddraft_app::state::AppState;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;

pub const USAGE: &str = "\
usage: soliddraft script run <script.ts> [--open <part.dwprt>] [--save <part.dwprt>] [--snapshot <out.png>]
       soliddraft script save <part.dwprt> [<out.ts>]
       soliddraft script types [<out.d.ts>]

run     Builds or edits a part with one TypeScript program. The part starts empty, or is
        the one --open names. The program runs on a copy first; when it ends without an
        error its commands become one undo step on the part, and the report prints as
        JSON: the volume, the mass, bodies that share space and what the script printed.
        When it fails nothing is written, and the reason prints with the script's line.
        A part built from nothing by a script keeps that script in its file.
          --open      start from a part file
          --save      write the part here afterwards; without it nothing is saved
          --snapshot  write a picture of the result here, as a PNG

save    Writes a part as a script, to a file or to standard output: the script the part
        keeps, or for a part built by hand one that makes the same features, names and
        sizes. The part file is only read.

types   Writes the TypeScript declarations of everything a script can call, to a file or
        to standard output.

A script reaches the part and nothing else: no files, no network and no other scripts.

Exit status: 0 when the script ran, 1 when it failed, and 2 for a usage error.
";

struct Options {
    script: PathBuf,
    open: Option<PathBuf>,
    save: Option<PathBuf>,
    snapshot: Option<PathBuf>,
}

fn options(args: &[String]) -> Result<Options, String> {
    let (mut script, mut open, mut save, mut snapshot) = (None, None, None, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let place = match arg.as_str() {
            "--open" => &mut open,
            "--save" => &mut save,
            "--snapshot" => &mut snapshot,
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            path if script.is_none() => {
                script = Some(PathBuf::from(path));
                continue;
            }
            other => return Err(format!("one script at a time; {other} is left over")),
        };
        *place = Some(PathBuf::from(args.next().ok_or_else(|| format!("{arg} needs a path"))?));
    }
    Ok(Options { script: script.ok_or("name a script file")?, open, save, snapshot })
}

pub fn run(args: &[String]) -> ExitCode {
    let usage = |error: String| {
        eprint!("script: {error}\n{USAGE}");
        ExitCode::from(2)
    };
    let done = match args.split_first() {
        Some((verb, rest)) if verb == "run" => match options(rest) {
            Ok(options) => run_script(&options).map(|report| println!("{report}")),
            Err(error) => return usage(error),
        },
        Some((verb, [part, out @ ..])) if verb == "save" && out.len() < 2 => {
            let mut state = AppState::new(Document::new("Part1", soliddraft_app::startup::kernel()));
            call_part(&mut state, "open", Path::new(part))
                .and_then(|()| soliddraft_app::script::save_as_script(&mut state.doc))
                .and_then(|text| match out.first() {
                    Some(path) => write(Path::new(path), text.as_bytes()),
                    None => {
                        print!("{text}");
                        Ok(())
                    }
                })
        }
        Some((verb, rest)) if verb == "types" && rest.len() < 2 => {
            let text = soliddraft_app::script::functions::declarations();
            match rest.first() {
                Some(path) => write(Path::new(path), text.as_bytes()),
                None => {
                    print!("{text}");
                    Ok(())
                }
            }
        }
        _ => return usage("say run, save or types".into()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", crate::said(&error));
            ExitCode::FAILURE
        }
    }
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Opens or saves the part through its command.
fn call_part(state: &mut AppState, command: &str, path: &Path) -> Result<(), String> {
    let caller = Caller::Mcp { client: "soliddraft script".into() };
    let out = call_checked(&mut AppTools { state }, command, json!({ "path": path }), &caller);
    if out.is_error { Err(format!("cannot {command} {}: {}", path.display(), out.content)) } else { Ok(()) }
}

fn run_script(options: &Options) -> Result<Value, String> {
    let name = options.script.display();
    let file_name = options.script.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let source = std::fs::read_to_string(&options.script).map_err(|e| format!("cannot read {name}: {e}"))?;
    let mut state = AppState::new(Document::new("Part1", soliddraft_app::startup::kernel()));
    if let Some(path) = &options.open {
        call_part(&mut state, "open", path)?;
    }
    let (report, snapshot) = soliddraft_app::script::run(&mut state.doc, &source, &file_name).map_err(|failure| {
        let at = failure.line.map(|line| format!(", line {line}")).unwrap_or_default();
        format!("{name}{at}: {}", failure.message)
    })?;
    if let (Some(path), Some(png)) = (&options.snapshot, snapshot) {
        write(path, &png)?;
    }
    if let Some(path) = &options.save {
        call_part(&mut state, "save", path)?;
    }
    Ok(report)
}
