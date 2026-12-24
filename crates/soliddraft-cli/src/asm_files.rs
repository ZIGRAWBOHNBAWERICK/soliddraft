//! `soliddraft asm pack`, `asm export` and `asm drawing`: the files an assembly writes.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;
use soliddraft_assembly::{AssemblyDocument, KernelSource, PackRequest, StepImport, pack_and_go, pack_zip};
use soliddraft_document::DocRef;
use soliddraft_kernel_api::Kernel;
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_scene::export::Weigh;

use super::asm::Args;

/// The drawing crate's repoint, as Pack and Go takes it.
pub(crate) fn repoint(bytes: &[u8], model: &DocRef) -> Result<Vec<u8>, String> {
    soliddraft_drawing::file::repoint(bytes, model).map_err(|e| e.to_string())
}

/// `asm pack <file.dwasm> <folder | out.zip> [--prefix P] [--suffix S] [--flatten] [--drawings]`.
pub(crate) fn pack(file: &Path, rest: &[String], a: &Args, search: Vec<PathBuf>) -> Result<bool, String> {
    let [into] = rest else { return Err("pack takes the assembly and a destination folder or .zip file".into()) };
    let zip = Path::new(into).extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    let request = PackRequest {
        root: file.to_path_buf(),
        into: PathBuf::from(into),
        prefix: a.value("--prefix").unwrap_or_default().to_owned(),
        suffix: a.value("--suffix").unwrap_or_default().to_owned(),
        flatten: a.value("--flatten").is_some(),
        search,
    };
    let drawings: Option<soliddraft_assembly::pack::Repoint> =
        if a.value("--drawings").is_some() { Some(&repoint) } else { None };
    let report = if zip { pack_zip(&request, drawings) } else { pack_and_go(&request, drawings) };
    let report = report.map_err(|e| e.to_string())?;
    if a.json {
        println!("{}", json!(report));
    } else {
        for f in &report.files {
            let how = if f.rewritten { "rewrote" } else { "copied" };
            println!("{how} {} -> {}", f.from.display(), f.to.display());
        }
        println!("packed {} files; open {}", report.files.len(), report.root.display());
    }
    Ok(true)
}

/// `asm import <file.dwasm> <file.step> [--replace]`: a STEP assembly as an assembly and its
/// parts.
pub(crate) fn import(file: &Path, rest: &[String], a: &Args) -> Result<bool, String> {
    let [source] = rest else { return Err("import takes the assembly to write and a STEP file".into()) };
    let replace = a.value("--replace").is_some();
    // Before the file is built, which takes a while.
    StepImport::target(Path::new(source), file, replace)?;
    let bytes = std::fs::read(source).map_err(|e| format!("{source}: {e}"))?;
    let kernel = Arc::new(CatallaxKernel::new());
    let import =
        StepImport::read(kernel, &bytes)?.ok_or_else(|| format!("{source} holds one part, not an assembly"))?;
    let (out, documents) = import.write(Path::new(source), file, replace)?;
    if a.json {
        println!(
            "{}",
            json!({ "assembly": out, "parts": documents.parts, "occurrences": documents.occurrences,
                "problems": documents.problems })
        );
    } else {
        println!("{}", documents.summary());
        println!("wrote {}", out.display());
    }
    Ok(true)
}

/// `asm export` to STEP: each distinct part once, each occurrence placed.
fn export_step(doc: &mut AssemblyDocument, out: &str, a: &Args) -> Result<bool, String> {
    let source = KernelSource::new(Arc::new(CatallaxKernel::new()));
    let written = soliddraft_assembly::write_step(doc, &source)?;
    soliddraft_document::save_atomic(Path::new(out), &written.bytes).map_err(|e| format!("cannot write {out}: {e}"))?;
    let notes: Vec<String> = written
        .notes
        .iter()
        .map(|(name, why)| format!("{name}: {}", soliddraft_app::geometry_message::for_user(why)))
        .collect();
    if a.json {
        println!("{}", json!({ "parts": written.parts, "occurrences": written.occurrences, "problems": notes }));
    } else {
        for note in &notes {
            println!("note: {note}");
        }
        println!("wrote {} parts, {} placed; {out}", written.parts, written.occurrences);
    }
    Ok(false)
}

/// What measures the parts for robot export.
fn weigh<R>(f: impl FnOnce(&Weigh) -> R) -> R {
    let source = KernelSource::new(super::asm::kernel());
    let measure = |k: &dyn Kernel, body| k.mass_properties(body).map_err(|e| e.to_string());
    f(&Weigh { source: &source, measure: &measure })
}

/// `asm export <file.dwasm> <out.step | .urdf | .xml | .sdf | .usda>`: the assembly as
/// STEP, or for robotics and simulation tools.
pub(crate) fn export(doc: &mut AssemblyDocument, rest: &[String], a: &Args) -> Result<bool, String> {
    let [out] = rest else {
        return Err("export takes the assembly and a .step, .urdf, .xml, .sdf or .usda file".into());
    };
    let extension = Path::new(out).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    if matches!(extension.as_deref(), Some("step" | "stp")) {
        return export_step(doc, out, a);
    }
    let (articulation, files) = weigh(|w| soliddraft_scene::export::export(doc, Path::new(out), w))?;
    if a.json {
        println!("{}", json!({ "articulation": articulation, "files": files }));
    } else {
        for line in articulation.report() {
            println!("{line}");
        }
        println!("wrote {} files; {}", files.len(), out);
    }
    Ok(false)
}

/// `asm robot <file.dwasm>`: the links, joints, collision shapes and checks an export
/// would write, without writing.
pub(crate) fn robot(doc: &mut AssemblyDocument, rest: &[String], a: &Args) -> Result<bool, String> {
    let [] = rest else { return Err("robot takes the assembly only".into()) };
    let articulation = weigh(|w| soliddraft_scene::export::articulate(doc, w))?;
    if a.json {
        println!("{}", json!(articulation));
    } else {
        for line in articulation.report() {
            println!("{line}");
        }
    }
    Ok(false)
}

/// `asm collision <file.dwasm> <path>... <shape>`: the collision shape robot export gives
/// each part.
pub(crate) fn collision(doc: &mut AssemblyDocument, rest: &[String]) -> Result<(), String> {
    let Some((shape, paths)) = rest.split_last() else { return Err("collision takes part paths and a shape".into()) };
    let shape = soliddraft_scene::export::collision::choice(shape)?;
    for path in super::asm::paths(paths)? {
        doc.set_collision_shape(&path, shape).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// `asm value <file.dwasm> <id> <name>=<number>...`: stores simulator values on a link or
/// joint of robot export.
pub(crate) fn value(doc: &mut AssemblyDocument, rest: &[String]) -> Result<(), String> {
    let [id, changes @ ..] = rest else { return Err("value takes a link or joint id and name=number".into()) };
    if changes.is_empty() {
        return Err("value takes a link or joint id and name=number".into());
    }
    let changes = changes
        .iter()
        .map(|change| {
            let (name, value) = change.split_once('=').ok_or_else(|| format!("{change} is not name=number"))?;
            let value = match value {
                "none" => None,
                v => Some(v.parse::<f64>().map_err(|_| format!("{v} is not a number"))?),
            };
            Ok((name.parse()?, value))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let articulation = weigh(|w| soliddraft_scene::export::articulate(doc, w))?;
    soliddraft_scene::export::set_values(doc, &articulation, id, &changes)
}

/// `asm read-values <file.dwasm> <robot file>`: the values and additions of an edited
/// robot file, stored in the assembly.
pub(crate) fn read_values(doc: &mut AssemblyDocument, rest: &[String], a: &Args) -> Result<(), String> {
    let [file] = rest else { return Err("read-values takes a .urdf or .xml file".into()) };
    let read = weigh(|w| soliddraft_scene::export::read_values(doc, Path::new(file), w))?;
    if a.json {
        println!("{}", json!(read));
    } else {
        println!("{}", read.words());
        for note in &read.notes {
            println!("note: {note}");
        }
    }
    Ok(())
}

/// `asm drawing <file.dwasm> <out.dwdrw> [--template ID] [--exploded]`:
/// a drawing of the assembly with a BOM and balloons; an existing drawing of the same
/// assembly is brought up to date instead, keeping its id and whatever was added to it.
pub(crate) fn drawing(doc: &mut AssemblyDocument, rest: &[String], a: &Args) -> Result<bool, String> {
    use soliddraft_drawing::assembly::{NewAssemblyDrawing, make_assembly_drawing, update_assembly_drawing};
    use soliddraft_drawing::file::{self, FileMeta};
    use soliddraft_kernel_api::drawing::StandardView;
    let [out] = rest else { return Err("drawing takes the assembly and a .dwdrw file".into()) };
    let out = Path::new(out);
    let old = out.exists().then(|| file::read(out).map_err(|e| e.to_string())).transpose()?;
    // An update keeps the bill the drawing was made with.
    let bom = old.as_ref().map(|(old, _)| soliddraft_app::assembly_files::drawing::drawn_view(old)).unwrap_or_default();
    let exact = soliddraft_app::assembly_files::drawing::exact_parts(doc, bom)?;
    let model = exact.model();
    let (drawing, meta, verb) = if let Some((old, meta)) = old {
        if old.model.id != Some(doc.id()) {
            return Err(format!("{} is a drawing of another document", out.display()));
        }
        let next = update_assembly_drawing(&old, &model).map_err(|e| e.to_string())?;
        (next, meta.rewritten("Catallax", Default::default()), "updated")
    } else {
        let exploded = a.value("--exploded").is_some();
        if exploded && model.exploded.is_empty() {
            return Err("the assembly has no exploded view; add explode steps first".into());
        }
        let template = a.value("--template").unwrap_or("iso-a3");
        if !soliddraft_drawing::library::library().templates.iter().any(|t| t.id == template) {
            return Err(format!("no template `{template}`"));
        }
        let new = NewAssemblyDrawing {
            template: soliddraft_drawing::library::template(template).template(),
            meta: soliddraft_drawing::DrawingMeta { title: doc.assembly().name.clone(), ..Default::default() },
            views: if exploded {
                vec![StandardView::Isometric]
            } else {
                vec![StandardView::Isometric, StandardView::Front]
            },
            scale: None,
            balloons: true,
            exploded,
        };
        let made = make_assembly_drawing(&model, &new).map_err(|e| e.to_string())?;
        (made, FileMeta::new("Catallax", Default::default()), "wrote")
    };
    let mut drawing = drawing;
    // The reference is stored relative to the drawing.
    if let Some(at) = doc.path() {
        drawing.model.set_path(out, at);
    }
    file::write(out, &drawing, &meta).map_err(|e| e.to_string())?;
    let balloons = drawing
        .sheets
        .iter()
        .flat_map(|s| &s.annotations)
        .filter(|x| matches!(x.body, soliddraft_drawing::AnnotationKind::Balloon { .. }))
        .count();
    let incomplete = model.views.incomplete();
    if a.json {
        let bom: Vec<_> = drawing.sheets.iter().flat_map(|s| &s.tables).flat_map(|t| t.bom.clone()).collect();
        let views = drawing.sheets[0].views.len();
        println!(
            "{}",
            json!({ "drawing": out, "bom": bom, "balloons": balloons, "views": views, "incomplete": incomplete })
        );
    } else {
        println!(
            "{verb} {} · {} BOM rows · {balloons} balloons{}",
            out.display(),
            model.bom.len(),
            soliddraft_app::assembly_files::drawing::incomplete_note(&incomplete)
        );
    }
    Ok(false)
}
