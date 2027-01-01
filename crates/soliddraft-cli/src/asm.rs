//! `soliddraft asm`: assemblies without a window.
//!
//! Every command that changes an assembly opens it, makes the change through the same
//! [`AssemblyDocument`] calls the interface uses, and saves it atomically.

use soliddraft_app::geometry_message::refusal;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use glam::{DQuat, DVec3};
use serde_json::{Value, json};
use soliddraft_assembly::{
    AssemblyDocument, ComponentId, Direction, DiskFiles, EndpointSelector, FaceSelector, Flags, Freshness,
    KernelSource, LoadState, MirrorAxis, MirrorChoice, MirrorPlane, OccurrenceIndex, OccurrencePath, OpenOptions,
    PatternId, PatternRule, Placement, RefChange,
};
use soliddraft_document::{DocKind, DocRef, identify_file};
use soliddraft_kernel_api::Kernel;
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_materials::{Appearance, Srgb};
use soliddraft_tessellation::Quality;

use crate::draw::search_folders;

pub(crate) const USAGE: &str = "\
usage: soliddraft asm new <file.dwasm> [--name <name>]
       soliddraft asm info <file.dwasm> [--json]
       soliddraft asm tree <file.dwasm> [--depth <n>] [--json]
       soliddraft asm insert <file.dwasm> <part.dwprt | sub.dwasm> [--at x,y,z] [--rotate ax,ay,az,deg]
       soliddraft asm pattern <file.dwasm> <component>... --linear dx,dy,dz --spacing <mm> --count <n>
                 [--second dx,dy,dz --spacing2 <mm> --count2 <n>]
       soliddraft asm pattern <file.dwasm> <component>... --circular ox,oy,oz,ax,ay,az --angle <deg> --count <n>
       soliddraft asm pattern <file.dwasm> <component>... --follow <component> --feature <name>
                 (each form also takes --skip <n,n,...>)
       soliddraft asm pattern <file.dwasm> --edit <pattern> [--count <n>] [--spacing <mm>] [--angle <deg>] [--skip <n,n,...>]
       soliddraft asm delete-pattern <file.dwasm> <pattern>
       soliddraft asm replace <file.dwasm> <component> <part.dwprt | sub.dwasm> [--every-copy]
       soliddraft asm mirror <file.dwasm> <component>... (--plane right|front|top | --face <path>=<face>) [--same | --opposite] [--part <path>=opposite|same[:x|y|z]]...
       soliddraft asm move <file.dwasm> <path>... (--to x,y,z | --by x,y,z) [--rotate ax,ay,az,deg]
       soliddraft asm hide|show|suppress|unsuppress <file.dwasm> <path>...
       soliddraft asm fix|float <file.dwasm> <component>...
       soliddraft asm colour <file.dwasm> <path>... (--rgb '#rrggbb' [--metallic <0-1>] [--roughness <0-1>] | --none)
       soliddraft asm quality <file.dwasm> [<path>... (--set <quality> | --none)] [--every <quality>] [--json]
       soliddraft asm rename <file.dwasm> <component> <name>
       soliddraft asm delete <file.dwasm> <component>...
       soliddraft asm config <file.dwasm> (list [--json] | add <name> | activate <name> | rename <name> <new> | delete <name>
                 | component <id> [<name> | --saved] [--json])
       soliddraft asm explode <file.dwasm> (list [--json] | add <path>... --direction x,y,z --distance <mm>
                 | edit <step> [--direction x,y,z] [--distance <mm>] | delete <step> | auto [--distance <mm>])
       soliddraft asm drawing <file.dwasm> <out.dwdrw> [--template <id>] [--exploded] [--json]
       soliddraft asm import <file.dwasm> <file.step> [--replace] [--json]
       soliddraft asm export <file.dwasm> <out.step | out.urdf | out.xml | out.sdf | out.usda> [--json]
       soliddraft asm robot <file.dwasm> [--json]
       soliddraft asm collision <file.dwasm> <path>... (auto | box | cylinder | sphere | hull | hulls | none)
       soliddraft asm value <file.dwasm> <link or joint id> (effort|velocity|damping|friction)=(<number> | none)...
       soliddraft asm read-values <file.dwasm> <robot.urdf | robot.xml | robot.sdf | robot.usda> [--json]
       soliddraft asm pack <file.dwasm> <folder | out.zip> [--prefix <text>] [--suffix <text>] [--flatten] [--drawings] [--json]
       soliddraft asm rebuild <file.dwasm> [--search <folder>]... [--json]
       soliddraft asm generate <folder> [--unique <n>] [--placements <n>] [--modules <n>] [--no-part-files] [--seed <n>]
       soliddraft asm bench <file.dwasm> [--size <w>x<h>] [--frames <n>] [--json]

new         Writes an empty assembly.

info        Opens the assembly, loads everything it shows and reports its id,
            revision, counts, loading states, references that have a newer version
            or are missing, how long each phase took and roughly how much memory
            the open assembly holds.

tree        Lists the occurrences with their paths, to the given depth (all by
            default).

insert      Places a part or an assembly, pinned at its current revision. --at is
            the position in millimetres, --rotate an axis and an angle in degrees.

pattern     Repeats components of the assembly: a linear pattern in one or two
            directions, a circular one about an axis through a point, or one that
            follows the holes, pattern or sketch points of another component's
            part. Counts include the seed; --skip leaves members out by number,
            the seed being 0. --edit changes a pattern; delete-pattern removes
            one and its copies.

replace     Puts another file in a component's place, or in that of every
            component placing the same file. Mates that no longer find their face
            or edge are kept, listed and left out of the solve.

mirror      Copies components as their mirror image across an assembly plane, or
            the flat face --face names, such as '4=Boss-Extrude1 · End cap': the
            same file turned when a part is symmetric, and otherwise a new
            opposite-hand file beside the source, which follows it on rebuild.
            --opposite makes new files of all, --same turns all and says which
            are then not the mirror image. --part chooses for one component, or one part inside
            an opposite-hand sub-assembly, by its path; same:x flips its X axis.

move        Places occurrences: --to sets the position relative to the assembly
            that holds each (with --rotate, the rotation too); --by moves them in
            the root's frame.

fix, float  A fixed component of the root does not move by drag, move, mate or
            solve. The first component inserted into an assembly, and every one
            of an imported STEP assembly, starts fixed.

hide, show, suppress, unsuppress
            Change occurrences. An occurrence below the root's own components is
            changed by an override in this assembly; its own file is untouched.

colour      Gives occurrences an assembly-level colour: every face of every part
            under each occurrence shows it in this assembly, replacing the parts'
            own colours. The part files keep theirs. --none takes it away.

quality     Shows how finely parts are tessellated in this assembly. With paths and
            --set, those occurrences and everything under them show at that
            quality instead of their parts' own; --none takes the override away.
            --every sets a quality for every part (auto: each part's own). A
            quality is auto, a slider position 1 to 10, or chord=MM,angle=DEG,...
            as for `soliddraft quality`. The settings are saved in the assembly but
            are not part of its revision.

rename      Names one of the root's components.

delete      Deletes components of the root, with patterns that only repeat them.

config      Lists, adds, activates, renames or deletes configurations. Each
            configuration keeps its own suppression, hidden flags, placements,
            part configurations, overrides, mate values, values and exploded
            view; the first one added also adds Default, the state the assembly
            had. Adding keeps the active one. Other commands change the active
            configuration. component shows which configuration of its file a
            component is placed in, or with a name places it in that one
            (--saved: the one the file was saved in). Mates that lose their face
            are named.

explode     Lists, adds, changes or deletes the steps of the active
            configuration's exploded view. Each step moves occurrences along a
            direction in the root's frame by a distance, after the steps before
            it. auto replaces them with one step per shown component, straight
            away from the middle (50 mm by default). An exploded view is for
            display and drawings; it never changes a placement. list --json
            also gives where each moved occurrence shows exploded.

drawing     Writes a drawing of the assembly: an isometric and a front view (or,
            with --exploded, the exploded isometric) with hidden lines removed
            across parts, a bill of materials listing every part with its
            quantity, and a balloon per row. When the drawing exists and shows
            this assembly it is brought up to date instead: views, BOM and
            balloons move with the assembly. Each part's line work is
            Catallax's view of that part; where one part hides another the
            hiding is measured on the parts' meshes and the view says so.
            Exports of the drawing work as for a part drawing.

import      Writes the assembly a STEP file holds as <file.dwasm>, with one part file
            for each distinct part and the sub-assemblies in a folder beside it
            named after it with .parts. Names, part numbers, colours and
            placements come from the file, and components have no mates. It names
            any part that could not be read and any mirrored copy. An existing
            <file.dwasm> is replaced only with --replace, and no other file is.
            A file of one part is refused.

export      Writes the assembly as STEP AP242 (.step, .stp): each distinct part
            once, each occurrence placed, sub-assemblies kept, with names, part
            numbers and colours. It names anything it could not write.
            Or writes it for robotics and simulation tools: URDF, MuJoCo's MJCF
            (.xml), SDFormat or OpenUSD text (.usda) for the SimReady
            Robot-Body profile, with meshes in a folder beside it. Parts the
            mates hold rigid are one link; joints come from the mates, with their
            limits; a joint that closes a loop is written in MJCF, SDF and OpenUSD
            and named where URDF leaves it out. Mass and inertia are the assembly's
            exact mass report. Each link has its own collision shapes. It prints the
            links, joints, checks and what it could not carry. The assembly is not
            changed.

robot       Prints what export would write and what its checks find: parts that
            overlap at the start, impossible inertia, unit slips, mates no joint
            can carry. Writes nothing.

value       Stores simulator values on a link or joint, by the id `asm robot` lists.
            A joint takes effort, velocity, damping and friction, in N or N·m, m/s or
            rad/s; a link takes friction. Exports write them.

read-values Reads an edited robot file back: the values of the links and joints it
            names, and whatever else a URDF, MJCF or SDF file adds, are stored in the
            assembly and written into later exports. What else an OpenUSD file adds is
            named and not kept.

collision   Chooses the collision shape export gives parts, saved in the assembly.
            auto lets export pick a box, cylinder or sphere where one fits, else
            a convex shape or a convex set.

pack        Pack and Go: copies the assembly and every document it references,
            at any depth, into a new or empty folder, so it opens there on its own,
            or into one zip when the destination ends in .zip.
            Parts are copied as they are; assemblies are written again with their
            references pointing at the copies. Ids are kept. --prefix and --suffix
            rename every copied file; --flatten puts them all in the folder itself;
            --drawings also brings the drawings in the assembly's folder whose model
            is packed. Nothing is written unless every reference is found, and
            nothing is replaced.

rebuild     Re-pins every reference at its document's current revision, refreshes
            the display copies and saves. Exits 1 when a reference is missing.

generate    Writes a large test assembly into the folder: unique part files under
            parts/, sub-assemblies under modules/ and root.dwasm. By default
            100,000 unique parts in 50 modules and 1,000,000 part occurrences.
            Each module places its parts once and stacks every one of them with
            one pattern. --no-part-files leaves the part files out (the
            assemblies open from their own copies all the same).

bench       Opens an assembly and uses it as a person would, through the app's
            viewport renderer on this machine's GPU, headless: frames while it
            loads and while the camera orbits, then select, move a part, move its
            whole module, hide and show, colour, and undo. Reports every phase's
            time, frame-time percentiles, frames over 100 ms, what was drawn, and
            memory.

Paths are occurrence ids from the root, such as 4/12 or 4/12:9.3 (member 3 of
pattern 9 of component 12); `asm tree` prints them.

  --search  another folder to look for documents in (repeatable)
  --json    print JSON
";

pub(crate) struct Args {
    files: Vec<String>,
    pub(crate) json: bool,
    pub(crate) saved: bool,
    search: Vec<PathBuf>,
    values: Vec<(String, String)>,
}

impl Args {
    pub(crate) fn value(&self, flag: &str) -> Option<&str> {
        self.values.iter().find(|(f, _)| f == flag).map(|(_, v)| v.as_str())
    }
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut a = Args { files: Vec::new(), json: false, saved: false, search: Vec::new(), values: Vec::new() };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--json" => a.json = true,
            "--saved" => a.saved = true,
            "--search" => a.search.push(PathBuf::from(it.next().ok_or("--search needs a folder")?)),
            f @ ("--none" | "--no-part-files" | "--flatten" | "--drawings" | "--exploded" | "--every-copy"
            | "--opposite" | "--same" | "--replace") => a.values.push((f.to_owned(), String::new())),
            f @ ("--name" | "--depth" | "--at" | "--rotate" | "--linear" | "--spacing" | "--count" | "--second"
            | "--spacing2" | "--count2" | "--circular" | "--angle" | "--to" | "--by" | "--rgb" | "--metallic"
            | "--roughness" | "--unique" | "--placements" | "--modules" | "--seed" | "--size" | "--frames"
            | "--set" | "--every" | "--direction" | "--distance" | "--prefix" | "--suffix" | "--template"
            | "--skip" | "--edit" | "--follow" | "--feature" | "--plane" | "--face" | "--part") => {
                let v = it.next().ok_or(format!("{f} needs a value"))?;
                a.values.push((f.to_owned(), v.clone()));
            }
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            s => a.files.push(s.to_owned()),
        }
    }
    Ok(a)
}

pub(crate) fn numbers<const N: usize>(flag: &str, text: &str) -> Result<[f64; N], String> {
    let v: Vec<f64> = text
        .split(',')
        .map(|t| t.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("{flag} takes {N} numbers separated by commas"))?;
    v.try_into().map_err(|_| format!("{flag} takes {N} numbers separated by commas"))
}

fn rotation(a: &Args) -> Result<Option<DQuat>, String> {
    a.value("--rotate")
        .map(|t| {
            let [x, y, z, deg] = numbers::<4>("--rotate", t)?;
            let axis = DVec3::new(x, y, z);
            if axis.length() < 1e-12 {
                return Err("--rotate needs a non-zero axis".to_owned());
            }
            Ok(DQuat::from_axis_angle(axis.normalize(), deg.to_radians()))
        })
        .transpose()
}

pub(crate) fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

fn options(a: &Args) -> OpenOptions {
    OpenOptions {
        search: search_folders(&a.search),
        display: Some(Arc::new(KernelSource::new(kernel()))),
        check_freshness: true,
        ..OpenOptions::default()
    }
}

/// `soliddraft asm <command> ...`.
pub(crate) fn run(args: &[String]) -> ExitCode {
    let Some(command) = args.first() else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    let a = match parse(&args[1..]) {
        Ok(a) => a,
        Err(e) => {
            eprint!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let Some(file) = a.files.first().map(PathBuf::from) else {
        eprint!("{command} needs an assembly file\n{USAGE}");
        return ExitCode::from(2);
    };
    let rest = &a.files[1..];
    let result = match command.as_str() {
        "new" => new(&file, &a),
        "import" => crate::asm_files::import(&file, rest, &a),
        "info" => info(&file, &a),
        "tree" => tree(&file, &a),
        "insert" => edit(&file, &a, |doc| insert(doc, rest, &a)),
        "pattern" => edit(&file, &a, |doc| pattern(doc, rest, &a)),
        "delete-pattern" => edit(&file, &a, |doc| {
            let [id] = rest else { return Err("delete-pattern takes a pattern id".into()) };
            doc.delete_pattern(pattern_id(id)?).map_err(refusal)
        }),
        "replace" => edit(&file, &a, |doc| replace(doc, rest, &a)),
        "mirror" => edit(&file, &a, |doc| mirror(doc, rest, &a)),
        "move" => edit(&file, &a, |doc| move_to(doc, rest, &a)),
        "hide" | "show" => edit(&file, &a, |doc| doc.set_hidden(&paths(rest)?, command == "hide").map_err(refusal)),
        "suppress" | "unsuppress" => {
            edit(&file, &a, |doc| doc.set_suppressed(&paths(rest)?, command == "suppress").map_err(refusal))
        }
        "fix" | "float" => edit(&file, &a, |doc| {
            let ids = rest.iter().map(|c| component(c)).collect::<Result<Vec<_>, _>>()?;
            doc.set_fixed(&ids, command == "fix").map_err(refusal)
        }),
        "colour" | "color" => edit(&file, &a, |doc| colour(doc, rest, &a)),
        "quality" if rest.is_empty() && a.value("--every").is_none() => quality_info(&file, &a),
        "quality" => edit(&file, &a, |doc| quality(doc, rest, &a)),
        "rename" => edit(&file, &a, |doc| match rest {
            [c, name] => doc.rename(component(c)?, Some(name.clone())).map_err(refusal),
            _ => Err("rename takes a component id and a name".into()),
        }),
        "delete" => edit(&file, &a, |doc| {
            let ids = rest.iter().map(|c| component(c)).collect::<Result<Vec<_>, _>>()?;
            doc.delete(&ids).map_err(refusal)
        }),
        "config" => edit_if(&file, &a, |doc| crate::asm_config::config(doc, rest, &a)),
        "explode" => edit_if(&file, &a, |doc| crate::asm_config::explode(doc, rest, &a)),
        "drawing" => edit_if(&file, &a, |doc| crate::asm_files::drawing(doc, rest, &a)),
        "export" => edit_if(&file, &a, |doc| crate::asm_files::export(doc, rest, &a)),
        "robot" => edit_if(&file, &a, |doc| crate::asm_files::robot(doc, rest, &a)),
        "collision" => edit(&file, &a, |doc| crate::asm_files::collision(doc, rest)),
        "value" => edit(&file, &a, |doc| crate::asm_files::value(doc, rest)),
        "read-values" => edit(&file, &a, |doc| crate::asm_files::read_values(doc, rest, &a)),
        "pack" => crate::asm_files::pack(&file, rest, &a, search_folders(&a.search)),
        "rebuild" => rebuild(&file, &a),
        "generate" => generate(&file, &a),
        "bench" => bench(&file, &a),
        _ => {
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("soliddraft asm: {e}");
            ExitCode::FAILURE
        }
    }
}

pub(crate) fn paths(texts: &[String]) -> Result<Vec<OccurrencePath>, String> {
    if texts.is_empty() {
        return Err("name at least one occurrence path".into());
    }
    texts.iter().map(|t| t.parse::<OccurrencePath>().map_err(refusal)).collect()
}

fn component(text: &str) -> Result<ComponentId, String> {
    text.parse::<u32>().map(ComponentId).map_err(|_| format!("{text} is not a component id"))
}

fn open(file: &Path, a: &Args) -> Result<AssemblyDocument, String> {
    let mut doc =
        AssemblyDocument::open(file, options(a)).map_err(|e| format!("{}: {}", file.display(), refusal(e)))?;
    doc.finish_loading();
    Ok(doc)
}

fn edit(file: &Path, a: &Args, f: impl FnOnce(&mut AssemblyDocument) -> Result<(), String>) -> Result<bool, String> {
    let mut doc = open(file, a)?;
    f(&mut doc)?;
    doc.finish_loading();
    let saved = doc.save(None).map_err(refusal)?;
    println!("saved {} (revision {})", saved.display(), doc.revision().short());
    Ok(true)
}

/// [`edit`] for a command that may only read: it saves when `f` says it changed something.
fn edit_if(
    file: &Path,
    a: &Args,
    f: impl FnOnce(&mut AssemblyDocument) -> Result<bool, String>,
) -> Result<bool, String> {
    let mut doc = open(file, a)?;
    if !f(&mut doc)? {
        return Ok(true);
    }
    doc.finish_loading();
    let saved = doc.save(None).map_err(refusal)?;
    println!("saved {} (revision {})", saved.display(), doc.revision().short());
    Ok(true)
}

fn new(file: &Path, a: &Args) -> Result<bool, String> {
    let name = a.value("--name").map(str::to_owned).unwrap_or_else(|| {
        file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Assembly".into())
    });
    let mut doc = AssemblyDocument::new(name);
    let saved = doc.save(Some(file)).map_err(refusal)?;
    println!("wrote {} ({})", saved.display(), doc.id());
    Ok(true)
}

fn insert(doc: &mut AssemblyDocument, rest: &[String], a: &Args) -> Result<(), String> {
    let [target] = rest else { return Err("insert takes one part or assembly file".into()) };
    let target = PathBuf::from(target);
    let identity = identify_file(&target).map_err(|e| format!("{}: {e}", target.display()))?;
    if !matches!(identity.kind, DocKind::Part | DocKind::Assembly) {
        return Err(format!("{} is a {}, not a part or an assembly", target.display(), identity.kind));
    }
    let here = doc.path().ok_or("the assembly has no file")?.to_path_buf();
    let mut r = DocRef::new(identity.id, identity.kind, "", identity.revision);
    r.set_path(&here, &target);
    let at = a.value("--at").map(|t| numbers::<3>("--at", t)).transpose()?.unwrap_or([0.0; 3]);
    let placement = Placement::new(rotation(a)?.unwrap_or(DQuat::IDENTITY), DVec3::from_array(at));
    let id = doc.insert(r, placement).map_err(refusal)?;
    println!("inserted {} as component {id}", target.display());
    Ok(())
}

fn pattern(doc: &mut AssemblyDocument, rest: &[String], a: &Args) -> Result<(), String> {
    let seeds = rest.iter().map(|c| component(c)).collect::<Result<Vec<_>, _>>()?;
    let count = |flag: &str| -> Result<u32, String> {
        a.value(flag)
            .ok_or(format!("the pattern needs {flag}"))?
            .parse()
            .map_err(|_| format!("{flag} takes a whole number"))
    };
    let number = |flag: &str| -> Result<f64, String> {
        a.value(flag).ok_or(format!("the pattern needs {flag}"))?.parse().map_err(|_| format!("{flag} takes a number"))
    };
    let skip = a
        .value("--skip")
        .map(|t| {
            t.split(',')
                .filter(|n| !n.trim().is_empty())
                .map(|n| n.trim().parse().map_err(|_| "--skip takes member numbers separated by commas".to_owned()))
                .collect::<Result<Vec<u32>, _>>()
        })
        .transpose()?;
    if let Some(id) = a.value("--edit") {
        let id = pattern_id(id)?;
        let old = doc.assembly().pattern(id).cloned().ok_or(format!("the assembly has no pattern {id}"))?;
        let mut rule = old.rule.clone();
        if a.value("--count").is_some() {
            match &mut rule {
                PatternRule::Linear { count: n, .. } | PatternRule::Circular { count: n, .. } => *n = count("--count")?,
                PatternRule::Driven { .. } => return Err("a followed pattern has the count its part has".into()),
            }
        }
        if let (Some(_), PatternRule::Linear { spacing, .. }) = (a.value("--spacing"), &mut rule) {
            *spacing = number("--spacing")?;
        }
        if let (Some(_), PatternRule::Circular { angle, .. }) = (a.value("--angle"), &mut rule) {
            *angle = number("--angle")?;
        }
        let skipped = skip.unwrap_or_else(|| old.left_out_under(&rule));
        let seeds = if seeds.is_empty() { old.seeds } else { seeds };
        doc.put_pattern(Some(id), seeds, rule, skipped).map_err(refusal)?;
        println!("changed pattern {id}");
        return Ok(());
    }
    let rule = if let Some(followed) = a.value("--follow") {
        let feature = a.value("--feature").ok_or("the pattern needs --feature")?;
        doc.follow_rule(component(followed)?, feature, &seeds, None).map_err(refusal)?
    } else if let Some(d) = a.value("--linear") {
        let second = match a.value("--second") {
            Some(s) => Some(Direction {
                direction: numbers::<3>("--second", s)?,
                spacing: number("--spacing2")?,
                count: count("--count2")?,
            }),
            None => None,
        };
        PatternRule::Linear {
            direction: numbers::<3>("--linear", d)?,
            spacing: number("--spacing")?,
            count: count("--count")?,
            second,
        }
    } else if let Some(c) = a.value("--circular") {
        let [ox, oy, oz, ax, ay, az] = numbers::<6>("--circular", c)?;
        PatternRule::Circular {
            origin: [ox, oy, oz],
            axis: [ax, ay, az],
            angle: number("--angle")?,
            count: count("--count")?,
        }
    } else {
        return Err("the pattern needs --linear, --circular or --follow".into());
    };
    let id = doc.put_pattern(None, seeds, rule, skip.unwrap_or_default()).map_err(refusal)?;
    println!("added pattern {id}");
    Ok(())
}

fn pattern_id(text: &str) -> Result<PatternId, String> {
    text.parse::<u32>().map(PatternId).map_err(|_| format!("{text} is not a pattern id"))
}

fn replace(doc: &mut AssemblyDocument, rest: &[String], a: &Args) -> Result<(), String> {
    let [id, file] = rest else { return Err("replace takes a component id and a file".into()) };
    let file = PathBuf::from(file);
    let bytes = std::fs::read(&file).map_err(|e| format!("{}: {}", file.display(), refusal(e)))?;
    let with = doc.reference_to(&file, &bytes).map_err(refusal)?;
    let done = doc.replace(component(id)?, with, a.value("--every-copy").is_some()).map_err(refusal)?;
    println!("replaced {} component(s)", done.components.len());
    for mate in &done.unresolved {
        println!("mate {mate} needs fixing: its face or edge is not there");
    }
    for note in &done.notes {
        println!("{note}");
    }
    Ok(())
}

/// What `--part` picks: `opposite`, or `same` with the axis it flips.
fn mirror_choice(text: &str) -> Result<MirrorChoice, String> {
    Ok(match text {
        "opposite" => MirrorChoice::Opposite { file: None },
        "same" => MirrorChoice::Same { flip: None },
        "same:x" => MirrorChoice::Same { flip: Some(MirrorAxis::X) },
        "same:y" => MirrorChoice::Same { flip: Some(MirrorAxis::Y) },
        "same:z" => MirrorChoice::Same { flip: Some(MirrorAxis::Z) },
        _ => return Err(format!("{text} is not opposite, same, same:x, same:y or same:z")),
    })
}

fn mirror(doc: &mut AssemblyDocument, rest: &[String], a: &Args) -> Result<(), String> {
    let plane = match (a.value("--plane"), a.value("--face")) {
        (Some(name), None) => MirrorPlane::datum(name).ok_or(format!("{name} is not right, front or top"))?,
        (None, Some(face)) => {
            let (path, name) = face.split_once('=').ok_or("--face takes <path>=<face name>")?;
            let path = path.parse().map_err(|e| format!("{path}: {e}"))?;
            let face = EndpointSelector { path, face: FaceSelector::Label(name.to_owned()) };
            doc.face_mirror_plane(&face).map_err(refusal)?
        }
        _ => return Err("mirror needs --plane right, front or top, or --face <path>=<face name>".into()),
    };
    let all = match (a.value("--same"), a.value("--opposite")) {
        (None, None) => MirrorChoice::Automatic,
        (Some(_), None) => MirrorChoice::Same { flip: None },
        (None, Some(_)) => MirrorChoice::Opposite { file: None },
        (Some(_), Some(_)) => return Err("mirror takes --same or --opposite, not both".into()),
    };
    let mut inner = BTreeMap::new();
    for (_, part) in a.values.iter().filter(|(flag, _)| flag == "--part") {
        let (path, choice) = part.split_once('=').ok_or("--part takes <path>=same or <path>=opposite")?;
        let path: OccurrencePath = path.parse().map_err(|e| format!("{path}: {e}"))?;
        inner.insert(path, mirror_choice(choice)?);
    }
    let items = rest
        .iter()
        .map(|c| component(c).map(|c| (c, inner.remove(&c.into()).unwrap_or_else(|| all.clone()))))
        .collect::<Result<Vec<_>, String>>()?;
    let done = doc.mirror(&plane, &items, &inner, &mut DiskFiles).map_err(refusal)?;
    for note in &done.notes {
        println!("{note}");
    }
    for file in &done.files {
        println!("wrote {}", file.display());
    }
    println!("added component(s) {}", done.components.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "));
    Ok(())
}

fn move_to(doc: &mut AssemblyDocument, rest: &[String], a: &Args) -> Result<(), String> {
    let paths = paths(rest)?;
    let rot = rotation(a)?;
    match (a.value("--to"), a.value("--by")) {
        (Some(t), None) => {
            let to = DVec3::from_array(numbers::<3>("--to", t)?);
            let mut moves = Vec::new();
            for p in &paths {
                let row = doc.table().find(p).ok_or(format!("no occurrence at {p}"))?;
                let r = rot.unwrap_or(doc.placed_local(row).rotation);
                moves.push((p.clone(), Placement::new(r, to)));
            }
            doc.move_to(&moves).map_err(refusal)
        }
        (None, Some(b)) => {
            let by = Placement::new(rot.unwrap_or(DQuat::IDENTITY), DVec3::from_array(numbers::<3>("--by", b)?));
            doc.move_by(&paths, &by).map_err(refusal)
        }
        _ => Err("move takes --to or --by".into()),
    }
}

fn colour(doc: &mut AssemblyDocument, rest: &[String], a: &Args) -> Result<(), String> {
    let paths = paths(rest)?;
    let appearance = match (a.value("--rgb"), a.value("--none")) {
        (Some(rgb), None) => {
            let base: Srgb = rgb.parse().map_err(|e: soliddraft_materials::ParseColourError| e.to_string())?;
            let factor = |flag: &str, default: f32| -> Result<f32, String> {
                a.value(flag)
                    .map(|v| v.parse::<f32>().map_err(|_| format!("{flag} takes a number")))
                    .transpose()
                    .map(|v| v.unwrap_or(default))
            };
            let id = format!("assembly-{}", base.to_string().trim_start_matches('#'));
            let mut ap = Appearance::new(id, base.to_string(), base);
            ap.metallic = factor("--metallic", 0.0)?;
            ap.roughness = factor("--roughness", 0.5)?;
            if ap.metallic > 0.0 || ap.roughness != 0.5 {
                ap.id = soliddraft_materials::AppearanceId(format!("{}-m{}-r{}", ap.id, ap.metallic, ap.roughness));
            }
            Some(ap)
        }
        (None, Some(_)) => None,
        _ => return Err("colour takes --rgb or --none".into()),
    };
    doc.set_colour(&paths, appearance).map_err(refusal)
}

fn quality(doc: &mut AssemblyDocument, rest: &[String], a: &Args) -> Result<(), String> {
    if let Some(q) = a.value("--every") {
        doc.set_viewport_quality(q.parse()?).map_err(refusal)?;
    }
    if rest.is_empty() {
        return Ok(());
    }
    let paths = paths(rest)?;
    let q = match (a.value("--set"), a.value("--none")) {
        (Some(q), None) => Some(q.parse::<Quality>()?),
        (None, Some(_)) => None,
        _ => return Err("quality with paths takes --set or --none".into()),
    };
    doc.set_quality(&paths, q).map_err(refusal)
}

/// The assembly's quality settings, and the definitions shown at a quality other than
/// their parts' own with their triangle counts.
fn quality_info(file: &Path, a: &Args) -> Result<bool, String> {
    let doc = open(file, a)?;
    let s = doc.settings();
    let defs: Vec<(String, String, usize)> = doc
        .store()
        .iter()
        .filter_map(|(_, d)| {
            let q = d.quality.as_ref()?;
            Some((d.label.clone(), q.describe(), d.mesh.as_ref().map_or(0, |m| m.triangle_count())))
        })
        .collect();
    if a.json {
        let out = json!({
            "every": s.viewport,
            "overrides": s.overrides,
            "definitions": defs.iter().map(|(l, q, t)| json!({"label": l, "quality": q, "triangles": t})).collect::<Vec<_>>(),
        });
        println!("{out}");
    } else {
        println!("{}", doc.name());
        let every = if s.viewport == Quality::Auto { "each part's own".to_owned() } else { s.viewport.describe() };
        println!("  every part  {every}");
        for o in &s.overrides {
            println!("  [{}]  {}", o.path, o.quality.describe());
        }
        for (label, q, t) in &defs {
            println!("  {label} at {q}: {t} triangles");
        }
    }
    Ok(true)
}

fn count(a: &Args, flag: &str, default: usize) -> Result<usize, String> {
    a.value(flag)
        .map(|v| v.replace('_', "").parse().map_err(|_| format!("{flag} takes a whole number")))
        .transpose()
        .map(|v| v.unwrap_or(default))
}

fn generate(dir: &Path, a: &Args) -> Result<bool, String> {
    let spec = crate::generate::Spec {
        unique: count(a, "--unique", 100_000)?,
        placements: count(a, "--placements", 1_000_000)?,
        modules: count(a, "--modules", 50)?,
        part_files: a.value("--no-part-files").is_none(),
        seed: count(a, "--seed", 1)? as u64,
    };
    let g = crate::generate::generate(dir, &spec)?;
    println!(
        "wrote {} ({} unique parts, about {} placements in {} modules; parts {:.1} s, assemblies {:.1} s, {:.0} MiB of assemblies)",
        g.root.display(),
        spec.unique,
        spec.placements,
        spec.modules,
        g.parts_seconds,
        g.assemblies_seconds,
        g.bytes as f64 / (1024.0 * 1024.0)
    );
    Ok(true)
}

fn bench(file: &Path, a: &Args) -> Result<bool, String> {
    let size = match a.value("--size") {
        Some(s) => {
            let (w, h) = s.split_once('x').ok_or("--size takes <width>x<height>")?;
            [
                w.parse().map_err(|_| "--size takes <width>x<height>")?,
                h.parse().map_err(|_| "--size takes <width>x<height>")?,
            ]
        }
        None => [1280, 800],
    };
    let report = crate::bench::run(file, size, count(a, "--frames", 120)?)?;
    if a.json {
        println!("{report}");
    } else {
        println!("{}", serde_json::to_string_pretty(&report).expect("a report serialises"));
    }
    Ok(report["stalls"].as_u64() == Some(0))
}

fn mib(bytes: usize) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn info(file: &Path, a: &Args) -> Result<bool, String> {
    let started = Instant::now();
    let mut doc =
        AssemblyDocument::open(file, options(a)).map_err(|e| format!("{}: {}", file.display(), refusal(e)))?;
    let structure = started.elapsed();
    let phases = doc.finish_loading();
    let total = started.elapsed();
    let store = doc.store();
    let counts = doc.table().counts();
    let states = store.counts();
    let (mut newer, mut missing) = (Vec::new(), Vec::new());
    for (_, d) in store.iter() {
        match &d.freshness {
            Freshness::NewerAvailable { now } => newer.push((d.label.clone(), d.key.revision.clone(), now.clone())),
            Freshness::Missing => missing.push(d.label.clone()),
            _ => {}
        }
    }
    let failed: Vec<(String, String)> = store
        .iter()
        .filter(|(_, d)| d.state == LoadState::Failed)
        .map(|(_, d)| (d.label.clone(), d.problem.clone().unwrap_or_default()))
        .collect();
    let unsettled: Vec<_> = doc.doubts().into_iter().map(|(name, why)| (name, refusal(why))).collect();
    let triangles: usize = doc
        .table()
        .all_flags()
        .iter()
        .zip(doc.table().definitions())
        .filter(|(f, _)| f.drawn_part())
        .filter_map(|(_, d)| store.get(*d).mesh.as_ref().map(|m| m.triangle_count()))
        .sum();
    let memory = doc.table().heap_bytes() + store.heap_bytes();
    let a_ = doc.assembly();
    if a.json {
        println!(
            "{}",
            json!({
                "file": file.display().to_string(),
                "id": doc.id(),
                "name": a_.name,
                "revision": doc.revision(),
                "mates": a_.mates,
                "values": a_.values,
                "sources": a_.sources.len(),
                "components": a_.components.len(),
                "patterns": a_.patterns.len(),
                "definitions": store.len(),
                "occurrences": { "parts": counts.parts, "drawn": counts.drawn, "assemblies": counts.assemblies,
                                 "hidden": counts.hidden, "suppressed": counts.suppressed },
                "states": LoadState::ALL.iter().zip(states).map(|(s, n)| (s.as_str().to_owned(), Value::from(n))).collect::<serde_json::Map<_, _>>(),
                "triangles_drawn": triangles,
                "newer": newer.iter().map(|(l, p, n)| json!({"document": l, "pinned": p, "now": n})).collect::<Vec<_>>(),
                "missing": missing,
                "failed": failed.iter().map(|(l, p)| json!({"document": l, "problem": p})).collect::<Vec<_>>(),
                "unsettled": unsettled.iter().map(|(l, p)| json!({"document": l, "problem": p})).collect::<Vec<_>>(),
                "seconds": { "structure": structure.as_secs_f64(), "display": phases.map(|p| p.0.as_secs_f64()),
                             "freshness": phases.map(|p| p.1.as_secs_f64()), "total": total.as_secs_f64() },
                "memory_mib": mib(memory),
            })
        );
    } else {
        println!("{} ({}) {}", a_.name, file.display(), doc.id());
        println!("  revision {}", doc.revision());
        println!(
            "  {} sources, {} components, {} patterns, {} definitions",
            a_.sources.len(),
            a_.components.len(),
            a_.patterns.len(),
            store.len()
        );
        println!(
            "  occurrences: {} parts ({} drawn, {} hidden, {} suppressed), {} assemblies",
            counts.parts, counts.drawn, counts.hidden, counts.suppressed, counts.assemblies
        );
        let states: Vec<String> = LoadState::ALL
            .iter()
            .zip(states)
            .filter(|(_, n)| *n > 0)
            .map(|(s, n)| format!("{n} {}", s.as_str()))
            .collect();
        println!("  definitions: {}", states.join(", "));
        println!("  {triangles} triangles drawn");
        for (l, p, n) in &newer {
            println!("  newer version: {l} pinned at {} is now {}", p.short(), n.short());
        }
        for l in &missing {
            println!("  missing: {l}");
        }
        for (l, p) in &failed {
            println!("  failed: {l}: {p}");
        }
        for (l, p) in &unsettled {
            println!("  out of date: {l}: {p}");
        }
        let phase =
            |d: Option<std::time::Duration>| d.map(|d| format!("{:.3} s", d.as_secs_f64())).unwrap_or("-".into());
        println!(
            "  opened in {:.3} s (structure {:.3} s, display {}, freshness {}), about {:.0} MiB",
            total.as_secs_f64(),
            structure.as_secs_f64(),
            phase(phases.map(|p| p.0)),
            phase(phases.map(|p| p.1)),
            mib(memory)
        );
    }
    Ok(missing.is_empty() && failed.is_empty())
}

fn tree(file: &Path, a: &Args) -> Result<bool, String> {
    let mut doc =
        AssemblyDocument::open(file, options(a)).map_err(|e| format!("{}: {}", file.display(), refusal(e)))?;
    for (name, why) in doc.doubts() {
        eprintln!("{name}: {}", refusal(why));
    }
    let depth: usize =
        a.value("--depth").map(|d| d.parse().map_err(|_| "--depth takes a number")).transpose()?.unwrap_or(usize::MAX);
    let t = doc.table();
    let mut rows = Vec::new();
    let mut stack: Vec<(OccurrenceIndex, usize)> =
        t.children(OccurrenceIndex::ROOT).collect::<Vec<_>>().into_iter().rev().map(|r| (r, 1)).collect();
    while let Some((r, d)) = stack.pop() {
        rows.push((r, d));
        if d < depth {
            stack.extend(t.children(r).collect::<Vec<_>>().into_iter().rev().map(|c| (c, d + 1)));
        }
    }
    let definitions: Vec<_> = rows.iter().map(|(r, _)| t.definition(*r)).collect();
    let shown: Vec<Option<String>> =
        definitions.into_iter().map(|d| doc.shown_configuration(d).map(|s| s.name.clone())).collect();
    let t = doc.table();
    if a.json {
        let list: Vec<Value> = rows
            .iter()
            .zip(&shown)
            .map(|((r, d), configuration)| {
                let f = t.flags(*r);
                let p = t.world(*r);
                json!({
                    "path": t.path(*r).to_string(), "depth": d, "label": doc.tree_label(*r),
                    "configuration": configuration,
                    "kind": if f.has(Flags::ASSEMBLY) { "assembly" } else { "part" },
                    "hidden": f.has(Flags::HIDDEN), "suppressed": f.has(Flags::SUPPRESSED),
                    "fixed": doc.is_fixed(&t.path(*r)),
                    "colour": t.colour(*r).map(|a| a.base_color.to_string()),
                    "quality": t.quality(*r).map(Quality::describe),
                    "translation": p.translation.to_array(), "rotation": p.rotation.to_array(),
                })
            })
            .collect();
        println!("{}", json!(list));
    } else {
        println!("{}", doc.name());
        for ((r, d), configuration) in rows.into_iter().zip(shown) {
            let f = t.flags(r);
            let mut marks = configuration.map(|name| format!(" <{name}>")).unwrap_or_default();
            if doc.is_fixed(&t.path(r)) {
                marks.push_str(" (fixed)");
            }
            if f.has(Flags::HIDDEN_SELF) {
                marks.push_str(" (hidden)");
            }
            if f.has(Flags::SUPPRESSED_SELF) {
                marks.push_str(" (suppressed)");
            }
            if f.has(Flags::COLOURED_SELF)
                && let Some(a) = t.colour(r)
            {
                marks.push_str(&format!(" ({})", a.base_color));
            }
            println!("{}{}  [{}]{marks}", "  ".repeat(d), doc.tree_label(r), t.path(r));
        }
    }
    Ok(true)
}

fn rebuild(file: &Path, a: &Args) -> Result<bool, String> {
    let mut doc = open(file, a)?;
    let report = doc.rebuild();
    if let Some(refusal) = &report.refusal {
        return Err(refusal.clone());
    }
    doc.finish_loading();
    let saved = doc.save(None).map_err(refusal)?;
    if a.json {
        println!(
            "{}",
            json!({
                "file": saved.display().to_string(),
                "revision": doc.revision(),
                "sources": report.sources.iter().map(|s| json!({
                    "source": s.source.0, "document": s.label,
                    "status": match s.status { RefChange::Unchanged => "unchanged", RefChange::Updated => "updated", RefChange::Missing => "missing" },
                    "before": s.before, "after": s.after, "moved_to": s.moved,
                })).collect::<Vec<_>>(),
                "notes": report.notes,
            })
        );
    } else {
        for s in &report.sources {
            match s.status {
                RefChange::Updated => println!("  {}: {} -> {}", s.label, s.before.short(), s.after.short()),
                RefChange::Missing => println!("  {}: missing, still pinned at {}", s.label, s.before.short()),
                RefChange::Unchanged => {}
            }
            if let Some(p) = &s.moved {
                println!("  {}: found at {p}", s.label);
            }
        }
        for note in &report.notes {
            println!("  {note}");
        }
        println!(
            "rebuilt {}: {} updated, {} unchanged, {} missing; saved {}",
            file.display(),
            report.updated(),
            report.sources.len() - report.updated() - report.missing(),
            report.missing(),
            saved.display()
        );
    }
    Ok(report.missing() == 0)
}
