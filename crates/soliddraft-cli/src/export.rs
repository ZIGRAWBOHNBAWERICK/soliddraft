//! `soliddraft export`: a part or a recipe's result as STEP, IGES, STL, 3MF or OBJ, without a window.

use soliddraft_app::geometry_message::refusal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use serde_json::json;
use soliddraft_document::DocKind;
use soliddraft_exchange::{Export, Format, Report};
use soliddraft_kernel_api::Kernel;
use soliddraft_kernel_catallax::{
    APP_REQUEST_WORK, APP_WORK_TARGET, CatallaxKernel, RequestWork, with_request_allowance,
};
use soliddraft_model::Document;
use soliddraft_tessellation::ExportTolerance;

pub(crate) const USAGE: &str = "\
usage: soliddraft export <part.dwprt | recipe.json> --out <file>... [--accuracy-mm <mm>] [--stand-in <file.step>] [--max-work <units>] [--json]

Exports a part file, rebuilt on the Catallax kernel, or a recipe's result. The
extension of each --out file picks its format:

  .step, .stp  STEP AP242, exact geometry, with Catallax's proven bound on the
               distance between the written and the exact geometry
  .iges, .igs  IGES 5.3, supported exact surfaces with a proven deviation bound
  .stl         binary STL from Catallax's mesh
  .3mf         3MF from Catallax's mesh, which must be closed
  .obj         Wavefront OBJ from Catallax's mesh, with face groups and normals

Meshes use the part's export tolerance (`soliddraft quality --export`); a recipe
uses the default, 0.01 mm. Each report gives what was written and how far it may
lie from the exact part. A part with a feature that did not build is refused.
STEP and IGES of a part whose file cannot be measured against it are written, and the
report says so. With --accuracy-mm, a STEP or IGES file that may lie farther from the
part than asked, or whose distance was not measured, is refused before any file is written.
IGES also refuses unsupported definitions; it never substitutes a mesh or fitted surface.

A part whose last feature is a lattice or gyroid exports its certified, labelled
STL. Its mass stand-in is written only when asked for with --stand-in: the
field's source envelope as a massless surface and unit-density proxy solids
whose proven moments lie inside the field's, never the field's boundary.

  --out       a file to write; repeat it for several formats
  --accuracy-mm  ask for this accuracy, for this export only: meshes are made to
              it, and a STEP or IGES file not shown to lie within it is refused.
              A larger value allows more deviation. Saved settings stay
  --stand-in  a .step file for a field part's mass stand-in
  --max-work  lower the request's deterministic work allowance from the
              application's 100000000 units. The whole request, opening and
              rebuilding the part included, runs on that one allowance and
              writes nothing when it runs out. The mesh files of a part with
              several bodies have one such allowance for each body. --json reports the work used
              and whether it passed the 20000000-unit target
  --json      print one JSON export report per file
";

/// What `export` was asked for.
#[derive(Debug)]
struct Args {
    input: PathBuf,
    outputs: Vec<(PathBuf, Format)>,
    json: bool,
    max_work: u64,
    accuracy_mm: Option<f64>,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let (mut input, mut outputs, mut json, mut max_work, mut accuracy_mm) =
        (None, Vec::new(), false, APP_REQUEST_WORK, None);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--accuracy-mm" => {
                let value = it.next().ok_or("--accuracy-mm needs a value in millimetres")?;
                let mm = value.parse().map_err(|_| format!("--accuracy-mm {value}: give a number"))?;
                ExportTolerance { chord_height: mm, ..ExportTolerance::default() }.check()?;
                accuracy_mm = Some(mm);
            }
            "--max-work" => {
                let value = it.next().ok_or("--max-work needs a number of units")?;
                max_work = value.parse().map_err(|_| format!("--max-work {value}: give a whole number of units"))?;
                if max_work > APP_REQUEST_WORK {
                    return Err(format!("--max-work {value}: above the application limit of {APP_REQUEST_WORK} units"));
                }
            }
            "--out" => {
                let path = PathBuf::from(it.next().ok_or("--out needs a file")?);
                let format = Format::of_path(&path).ok_or_else(|| {
                    format!("{}: give a .step, .stp, .iges, .igs, .stl, .3mf or .obj file", path.display())
                })?;
                outputs.push((path, format));
            }
            "--stand-in" => {
                let path = PathBuf::from(it.next().ok_or("--stand-in needs a file")?);
                if !Format::StandIn.suits(&path) {
                    return Err(format!("{}: a mass stand-in is a .step or .stp file", path.display()));
                }
                outputs.push((path, Format::StandIn));
            }
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag}")),
            path if input.is_none() => input = Some(PathBuf::from(path)),
            extra => return Err(format!("one part or recipe at a time, not also {extra}")),
        }
    }
    let input = input.ok_or("no part or recipe given")?;
    if outputs.is_empty() {
        return Err("no --out file given".into());
    }
    Ok(Args { input, outputs, json, max_work, accuracy_mm })
}

pub(crate) fn run(args: &[String]) -> ExitCode {
    let a = match parse(args) {
        Ok(a) => a,
        Err(e) => {
            eprint!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match export(&a) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn export(a: &Args) -> Result<(), String> {
    // The file being made, for a refusal that has to name it.
    let making = std::cell::Cell::new(None);
    let (built, mut work) = with_request_allowance(a.max_work, || build(a, &making));
    let exports = match built {
        Ok(Built { made, several: Some(doc) }) if !work.exhausted => {
            // A mesh file of several bodies holds each to the allowance, not the file: it has
            // one allowance for every body in it.
            let limit = a.max_work.saturating_mul(doc.live_bodies().len() as u64);
            let (rest, more) = with_request_allowance(limit, || {
                let left = a.outputs.iter().zip(made).map(|((_, format), made)| match made {
                    Some(export) => Ok(export),
                    None => {
                        making.set(Some(*format));
                        doc.export_at(*format, a.accuracy_mm)
                    }
                });
                left.collect::<Result<Vec<_>, _>>().map_err(|e| format!("{}: {e}", a.input.display()))
            });
            work = RequestWork { used: work.used + more.used, limit, exhausted: more.exhausted };
            rest
        }
        built => built.map(|built| built.made.into_iter().flatten().collect()),
    };
    if work.exhausted {
        // An exact format that ran out says which, and what to write in its place.
        let exact = match making.get() {
            Some(Format::Iges) => Some("IGES export reached its calculation limit, so export the part as STEP"),
            Some(Format::Step) => {
                Some("STEP export reached its calculation limit, so export STL or try a simpler part")
            }
            _ => None,
        };
        if let Some(why) = exact {
            return Err(format!("{}: {why}. No files were written", a.input.display()));
        }
        // A mesh can be asked for coarser.
        let name = making.get().map_or("The", Format::name);
        return Err(format!(
            "{}: {name} export reached its calculation limit. No files were written. Try \
             --accuracy-mm <mm> with a coarser value; larger values allow more deviation and leave saved \
             settings unchanged.",
            a.input.display()
        ));
    }
    publish(a, &exports.map_err(|error| coarser_hint(a, error))?, work)
}

/// `error`, the input's name and then why, in the user's words, with what to try.
fn coarser_hint(a: &Args, error: String) -> String {
    let coarsen = a.outputs.iter().any(|(_, format)| matches!(format, Format::Stl | Format::ThreeMf | Format::Obj))
        && soliddraft_app::print_check::can_coarsen(&error);
    let name = format!("{}: ", a.input.display());
    let error = match error.strip_prefix(&name) {
        Some(why) => format!("{name}{}", refusal(why)),
        None => refusal(&error),
    };
    if coarsen {
        let error = error.trim_end_matches('.');
        format!(
            "{error}. No files were written. Try --accuracy-mm <mm> with an explicitly coarser value; larger values allow more deviation and leave saved settings unchanged."
        )
    } else {
        error
    }
}

/// The files made under the request's own allowance, in the order asked for.
struct Built {
    made: Vec<Option<Export>>,
    /// The part, when it has several bodies and mesh files of them are still to be made.
    several: Option<Document>,
}

/// Opens or builds the input and makes every requested file but a mesh of several bodies,
/// writing nothing.
fn build(a: &Args, making: &std::cell::Cell<Option<Format>>) -> Result<Built, String> {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let at = |e: String| format!("{}: {e}", a.input.display());
    let exports = match DocKind::of_path(&a.input) {
        Some(DocKind::Part) => {
            let doc = Document::open(&a.input, kernel.clone()).map_err(|e| at(e.to_string()))?;
            let several = doc.live_bodies().len() > 1;
            let later = |f: Format| several && matches!(f, Format::Stl | Format::ThreeMf | Format::Obj);
            let made = a
                .outputs
                .iter()
                .map(|(_, f)| {
                    if later(*f) {
                        return Ok(None);
                    }
                    making.set(Some(*f));
                    doc.export_at(*f, a.accuracy_mm).map(Some)
                })
                .collect::<Result<Vec<_>, _>>()
                .map_err(at)?;
            let several = a.outputs.iter().any(|(_, f)| later(*f)).then_some(doc);
            return Ok(Built { made, several });
        }
        Some(kind) => return Err(at(format!("export takes a part or a recipe, not a {kind}"))),
        None => {
            let text = std::fs::read_to_string(&a.input).map_err(|e| at(e.to_string()))?;
            let recipe = soliddraft_recipe::parse(&text).map_err(|e| at(e.to_string()))?;
            let (body, work_by_step) = soliddraft_recipe::build_body_with_work(kernel.as_ref(), &recipe)
                .map_err(|e| at(crate::recipe_refusal(e)))?;
            let tolerance = ExportTolerance {
                chord_height: a.accuracy_mm.unwrap_or(ExportTolerance::default().chord_height),
                ..ExportTolerance::default()
            };
            a.outputs
                .iter()
                .map(|(_, f)| {
                    making.set(Some(*f));
                    let mut out = soliddraft_exchange::export(kernel.as_ref(), body, &recipe.name, *f, &tolerance)?;
                    if let Some(proof) = &mut out.proof {
                        for feature in &mut proof.features {
                            feature.work_used = work_by_step.get(&feature.id).copied().flatten();
                        }
                    }
                    Ok(out)
                })
                .collect::<Result<Vec<_>, soliddraft_exchange::ExportError>>()
                .map_err(|e| at(e.to_string()))?
        }
    };
    Ok(Built { made: exports.into_iter().map(Some).collect(), several: None })
}

/// Why a STEP or IGES file is not one within `asked` millimetres of its part, if it is not.
fn over(report: &Report, asked: f64) -> Option<String> {
    let unmeasured = "the file's distance from the part was not measured";
    let farther = |format: &str, mm: f64| {
        (mm > asked).then(|| {
            let mm = soliddraft_exchange::bound_mm(mm);
            format!("{format} export refused: the file may lie {mm} mm from the part, over the {asked} mm asked for")
        })
    };
    match report {
        Report::Step(step) => match &step.approximate {
            // Rounding of the written lengths bounds no distance from the part.
            Some(approximate) => Some(format!(
                "STEP export refused: {asked} mm was asked for, the part is built within {} mm, and {unmeasured}",
                approximate.tolerance_mm
            )),
            None if step.tolerant => Some(format!("STEP export refused: {asked} mm was asked for, and {unmeasured}")),
            // A fitted surface's distance from its definition adds to the file's own.
            None => farther(
                "STEP",
                if step.fit_mm > 0.0 { step.max_deviation_mm + step.fit_mm } else { step.max_deviation_mm },
            ),
        },
        Report::Iges(iges) if iges.approximate => {
            Some(format!("IGES export refused: {asked} mm was asked for, and {unmeasured}"))
        }
        Report::Iges(iges) => farther("IGES", iges.max_deviation_mm),
        Report::Mesh(_) | Report::FieldMesh(_) | Report::StandIn(_) => None,
    }
}

fn publish(a: &Args, exports: &[Export], work: RequestWork) -> Result<(), String> {
    // Only a tolerance that was asked for can refuse a file that was made. The whole batch is
    // checked before any destination is created or replaced.
    if let Some(asked) = a.accuracy_mm {
        for ((path, _), out) in a.outputs.iter().zip(exports) {
            if let Some(why) = over(&out.report, asked) {
                return Err(format!("{}: {why}. No files were written", path.display()));
            }
        }
    }
    for ((path, format), out) in a.outputs.iter().zip(exports) {
        write(path, out)?;
        report(path, *format, out, a.json, work);
    }
    Ok(())
}

fn write(path: &Path, out: &Export) -> Result<(), String> {
    out.write_with(path, |path, bytes| {
        soliddraft_document::save_atomic(path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))
    })
}

fn report(path: &Path, format: Format, out: &Export, json: bool, work: RequestWork) {
    if json {
        let request_work = json!({
            "used": work.used, "limit": work.limit, "exhausted": work.exhausted,
            "target": APP_WORK_TARGET, "over_target": work.used > APP_WORK_TARGET,
        });
        println!(
            "{}",
            json!({
                "file": path, "format": format, "bytes": out.bytes.len(), "report": out.report,
                "request_work": request_work,
            })
        );
    } else {
        println!("{}: {}, {}", path.display(), format.name(), out.report.summary());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn outputs_pick_their_formats() {
        let a =
            parse(&args("bracket.json --out a.step --out a.IGS --out b.STL --out c.3mf --out d.OBJ --json")).unwrap();
        assert_eq!(a.outputs.iter().map(|(_, f)| *f).collect::<Vec<_>>(), Format::ALL);
        assert!(a.json);
        assert!(parse(&args("bracket.json --out a.iges")).is_ok());
        assert!(parse(&args("bracket.json")).unwrap_err().contains("--out"));
        assert!(parse(&args("--out a.step")).unwrap_err().contains("no part"));
        assert!(parse(&args("a.json b.json --out a.step")).unwrap_err().contains("one part"));
        let a = parse(&args("part.dwprt --stand-in mass.stp --out part.stl")).unwrap();
        assert_eq!(a.outputs.iter().map(|(_, f)| *f).collect::<Vec<_>>(), [Format::StandIn, Format::Stl]);
        assert!(parse(&args("part.dwprt --stand-in mass.stl")).unwrap_err().contains(".step or .stp"));
        assert_eq!(parse(&args("part.dwprt --out p.stl")).unwrap().max_work, 100_000_000);
        assert_eq!(parse(&args("part.dwprt --out p.stl --max-work 20000000")).unwrap().max_work, 20_000_000);
        assert_eq!(parse(&args("part.dwprt --out p.stl --max-work 100000000")).unwrap().max_work, 100_000_000);
        assert!(parse(&args("part.dwprt --out p.stl --max-work lots")).unwrap_err().contains("whole number"));
        let above = parse(&args("part.dwprt --out p.stl --max-work 100000001")).unwrap_err();
        assert!(above.contains("above the application limit of 100000000 units"), "{above}");
    }

    #[test]
    fn only_an_asked_tolerance_refuses_a_file_and_then_no_destination_changes() {
        let dir = std::env::temp_dir().join(format!("soliddraft-export-refusal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("first.stl");
        let second = dir.join("second.step");
        let a = Args {
            accuracy_mm: Some(0.0001),
            input: "unused.json".into(),
            outputs: vec![(first.clone(), Format::Stl), (second.clone(), Format::Step)],
            json: true,
            max_work: APP_REQUEST_WORK,
        };
        let work = RequestWork { used: 1, limit: APP_REQUEST_WORK, exhausted: false };
        let step = |within_tolerance| Export {
            bytes: b"must not be published".to_vec(),
            proof: Some(soliddraft_exchange::proof::ProofReport::default()),
            pmi: None,
            report: Report::Step(soliddraft_kernel_api::StepReport {
                max_deviation: if within_tolerance { "0" } else { "0.001" }.into(),
                max_deviation_mm: if within_tolerance { 0.0 } else { 0.001 },
                fit_mm: 0.0,
                within_tolerance,
                solids: 1,
                faces: 6,
                edges: 12,
                vertices: 8,
                fitted_curves: 0,
                added_vertices: 0,
                added_edges: 0,
                removed_faces: 0,
                removed_edges: 0,
                warnings: Vec::new(),
                approximate: None,
                tolerant: false,
            }),
        };
        let mesh = Export {
            bytes: b"mesh must not be published".to_vec(),
            proof: None,
            pmi: None,
            report: Report::Mesh(soliddraft_exchange::MeshReport {
                triangles: 12,
                vertices: 8,
                chord_height: Some(0.01),
                sampled: false,
                missed_mm: None,
                print_check: None,
                closed: true,
                unavailable_controls: Vec::new(),
            }),
        };
        let exports = [mesh, step(false)];
        let error = publish(&a, &exports, work).unwrap_err();
        assert!(error.contains("second.step"));
        assert!(error.contains("may lie 0.001") && error.contains("0.0001 mm asked for"), "{error}");
        assert!(!first.exists());
        assert!(!second.exists());

        std::fs::write(&first, b"existing first").unwrap();
        std::fs::write(&second, b"existing second").unwrap();
        assert!(publish(&a, &exports, work).is_err());
        assert_eq!(std::fs::read(&first).unwrap(), b"existing first");
        assert_eq!(std::fs::read(&second).unwrap(), b"existing second");

        // A fully accepted batch still publishes the exact bytes it was given.
        let first = dir.join("first.step");
        let a = Args { outputs: vec![(first.clone(), Format::Step), (second.clone(), Format::Step)], ..a };
        let accepted = [step(true), step(true)];
        publish(&a, &accepted, work).unwrap();
        assert_eq!(std::fs::read(&first).unwrap(), accepted[0].bytes);
        assert_eq!(std::fs::read(&second).unwrap(), accepted[1].bytes);

        // An approximate part's file rounds its lengths finely, but that bounds no distance
        // from the part, and neither is it known for a part that is not exact.
        let mut approximate = step(false);
        if let Report::Step(report) = &mut approximate.report {
            report.max_deviation = soliddraft_kernel_api::NOT_ESTABLISHED.into();
            report.max_deviation_mm = 0.0;
            report.approximate =
                Some(soliddraft_kernel_api::ApproximateStep { tolerance_mm: 0.01, max_length_rounding_mm: 1e-12 });
        }
        let mut tolerant = step(false);
        if let Report::Step(report) = &mut tolerant.report {
            report.max_deviation = soliddraft_kernel_api::NOT_ESTABLISHED.into();
            report.max_deviation_mm = 0.0;
            report.tolerant = true;
        }
        for (name, out, said) in [("third.step", approximate, "built within 0.01 mm"), ("fourth.step", tolerant, "")] {
            let path = dir.join(name);
            let outputs = vec![(path.clone(), Format::Step)];
            let asked = Args { outputs, input: "unused.json".into(), ..a };
            let error = publish(&asked, std::slice::from_ref(&out), work).unwrap_err();
            assert!(error.contains("0.0001 mm was asked for") && error.contains("was not measured"), "{error}");
            assert!(error.contains(said), "{error}");
            assert!(!path.exists());
            // An ordinary save writes the same file and says the same of it.
            let ordinary = Args { accuracy_mm: None, ..asked };
            publish(&ordinary, std::slice::from_ref(&out), work).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), out.bytes);
            assert!(out.report.summary().ends_with("the file's distance from the part was not measured"));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
