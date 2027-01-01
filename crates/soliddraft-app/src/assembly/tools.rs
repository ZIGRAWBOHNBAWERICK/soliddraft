//! Assembly commands shared by MCP and the scenario runner.

use super::*;
use crate::mates::tools::refused;
use serde_json::{Value, json};
use soliddraft_assembly::Step;

/// The assembly's cuts and hole series, each with how its parts came out.
fn cuts(doc: &soliddraft_assembly::AssemblyDocument) -> Vec<Value> {
    let results = doc.cut_results();
    doc.assembly()
        .cuts
        .iter()
        .map(|cut| {
            let parts: Vec<_> = results.iter().filter(|r| r.cut == cut.id).map(crate::assembly_cuts::spoken).collect();
            json!({
                "id": cut.id, "name": cut.name, "kind": cut.kind, "suppressed": cut.suppressed,
                "start": cut.start, "parts": cut.parts, "results": parts,
                "into_parts": cut.written.is_some(), "out_of_date": doc.cut_out_of_date(cut.id),
            })
        })
        .collect()
}

/// Where the view has `row` under its parent and in the root, and its box: exploded, posed or
/// dragged as it is. A mate that is shown and not accepted has moved nothing here.
fn lies_at(
    s: &AssemblySession,
    row: OccurrenceIndex,
) -> (soliddraft_assembly::Placement, soliddraft_assembly::Placement, soliddraft_assembly::Aabb) {
    let (doc, table) = (&s.doc, s.doc.table());
    if doc.previewed() {
        return (doc.placed_local(row), doc.placed_world(row), doc.placed_bounds(row));
    }
    (table.local(row), table.world(row), table.bounds(row))
}

pub(crate) fn summary(state: &mut AppState) -> Option<Value> {
    refresh(state);
    let s = state.assembly.session.as_mut()?;
    s.doc.finish_loading();
    // A loader may have reported file freshness while an open part was edited.
    s.doc.refresh_references(state.assembly.last_open.clone());
    let components: Vec<_> = s.components().into_iter().map(|row| {
        let definition = s.doc.table().definition(row);
        let configuration = s.doc.shown_configuration(definition).map(|shown| shown.name.clone());
        let table = s.doc.table();
        let def = s.doc.store().get(table.definition(row));
        let reference = s.doc.reference(table.definition(row));
        let (shown, _, bounds) = lies_at(s, row);
        // An exploded view or a simulator's pose moves only what is shown. A drag preview
        // shows its pose here.
        let placement = if s.doc.dragging() { shown } else { s.doc.placed_local(row) };
        let (status, now) = freshness(def);
        json!({
            "path": table.path(row),
            "document": def.key.document, "configuration": configuration,
            "shown": def.key.revision,
            "pinned": reference.map(|r| &r.pinned),
            "now": now, "status": status, "warning": warning(def),
            "fixed": s.doc.is_fixed(&table.path(row)), "floating": !s.doc.is_fixed(&table.path(row)),
            "translation": placement.translation.to_array(), "rotation": placement.rotation.to_array(),
            "bounds": if bounds.is_empty() { Value::Null } else { json!({ "min": bounds.min.to_array(), "max": bounds.max.to_array() }) },
            "display": def.state.as_str(),
        })
    }).collect();
    let (mates, values, solver) = crate::mates::tools::rows(s);
    let occurrences = occurrences(s);
    let mut out = json!({
        "active": state.assembly.active, "name": s.doc.name(), "path": s.doc.path(),
        "revision": s.doc.revision(), "geometry_hash": s.doc.assembly().geometry_hash(), "dirty": s.doc.is_dirty(), "undo": s.doc.undo_label(),
        "components": components, "occurrences": occurrences, "mates": mates, "values": values, "solver": solver,
        "patterns": s.doc.assembly().patterns, "cuts": cuts(&s.doc), "unresolved_mates": unresolved(&s.doc),
        "proof_rebuilds": s.doc.parts_rebuilt_for_proofs(),
        "configured": crate::configurations::tools::describe(&s.doc),
        "accepted_state": accepted_state(s),
        "import": imported(s),
        "pmi": pmi_view(&s.doc.assembly().pmi),
    });
    // What the last command buried, or moved clear, for whoever asked for it.
    if let Some(said) = state.assembly.session.as_ref().and_then(|s| crate::mates::reached(&s.doc)) {
        out["note"] = json!(said);
    }
    Some(out)
}

/// The assembly's own manufacturing information as a person reads it: its notes and each
/// size or tolerance the file attaches to the assembly itself.
pub(crate) fn pmi_view(pmi: &soliddraft_assembly::AssemblyPmi) -> Value {
    let items: Vec<Value> = pmi
        .items
        .iter()
        .map(|item| {
            json!({
                "name": item.name,
                "kind": item.kind,
                "callout": item.callout(),
                "description": item.description,
                "nominal_mm": item.nominal,
                "tolerance": item.tolerance,
                "characteristic": item.characteristic,
                "datums": item.datums,
            })
        })
        .collect();
    json!({ "notes": pmi.notes, "items": items })
}

/// The names of the mates a replaced part left without their face or edge.
fn unresolved(doc: &AssemblyDocument) -> Vec<&str> {
    let truth = doc.assembly();
    truth.known_mates().filter(|m| truth.unresolved_mates.contains(&m.id())).map(|m| m.name()).collect()
}

/// What the scene import that wrote the assembly recorded, in brief: the source file and
/// its digest, units, up axis, and the joints by name. `null` for an assembly no import
/// wrote.
fn imported(s: &AssemblySession) -> Value {
    let Some(record) = s.doc.assembly().import.as_deref().and_then(|t| serde_json::from_str::<Value>(t).ok()) else {
        return Value::Null;
    };
    let joints: Vec<&Value> = record["joints"].as_array().into_iter().flatten().map(|j| &j["name"]).collect();
    let mut brief = json!({
        "source": record["source"], "units": record["units"], "up_axis": record["up_axis"],
        "bounds": record["bounds"], "joints": joints, "notes": record["notes"],
    });
    crate::brief::shorten(&mut brief);
    brief
}

/// How a definition's pinned revision compares with its document now, and the revision
/// now when it is known.
fn freshness(def: &soliddraft_assembly::Definition) -> (&'static str, Option<&soliddraft_document::ContentHash>) {
    match &def.freshness {
        Freshness::Current => ("current", Some(&def.key.revision)),
        Freshness::NewerAvailable { now } => ("newer_available", Some(now)),
        Freshness::Missing | Freshness::Unchecked => ("missing", None),
    }
}

/// The occurrences inside sub-assemblies whose documents have moved on. The root's Update
/// does not reach them: each sub-assembly is updated on its own, then the root accepts it.
fn nested_newer(s: &AssemblySession) -> Value {
    let table = s.doc.table();
    let rows: Vec<Value> = (1..table.len() as u32)
        .map(OccurrenceIndex)
        .filter(|r| !table.flags(*r).has(Flags::REMOVED) && table.parent(*r) != Some(OccurrenceIndex::ROOT))
        .filter_map(|r| {
            let def = s.doc.store().get(table.definition(r));
            let Freshness::NewerAvailable { now } = &def.freshness else { return None };
            let holder = table.parent(r).map(|p| table.path(p)).unwrap_or_default();
            Some(json!({ "path": table.path(r), "holder": holder, "document": def.key.document, "pinned": def.key.revision, "now": now }))
        })
        .collect();
    Value::Array(rows)
}

/// The motions of a rigid body, as the solver names them.
const MOTIONS: [&str; 6] = ["translate_x", "translate_y", "translate_z", "spin_x", "spin_y", "spin_z"];

/// Every occurrence at any depth, keyed by its path: where it comes from, where it sits in
/// its own assembly and in the root, what it shows, the mates it takes part in and the
/// motions it keeps on its own.
fn occurrences(s: &mut AssemblySession) -> Value {
    let participation = s.doc.mate_participation();
    let free = s.doc.solver().free;
    let table = s.doc.table();
    let mut out = serde_json::Map::new();
    for row in (1..table.len() as u32).map(OccurrenceIndex) {
        let flags = table.flags(row);
        if flags.has(Flags::REMOVED) {
            continue;
        }
        let path = table.path(row);
        let def = s.doc.store().get(table.definition(row));
        let reference = s.doc.reference(table.definition(row));
        let parent = table.parent(row).map(|p| table.path(p)).unwrap_or_default();
        let (local, world, bounds) = lies_at(s, row);
        let mates = participation.get(&path).cloned().unwrap_or_default();
        let kind = if flags.has(Flags::ASSEMBLY) {
            "assembly"
        } else if def.kind == DocKind::Mesh {
            "mesh"
        } else {
            "part"
        };
        let flexible = flags.has(Flags::ASSEMBLY) && s.doc.is_flexible(&path);
        // What no mate reads and nothing fixes keeps all six: a part, or a rigid subassembly
        // as one body, but not the parts in it. A pattern member follows its seed.
        let alone = mates.is_empty()
            && !s.doc.is_fixed(&path)
            && !flexible
            && !flags.has(Flags::SUPPRESSED)
            && s.doc.mover(&path) == path
            && path.steps().iter().all(|s| s.member.is_none());
        let motions: Vec<&str> = if alone {
            MOTIONS.to_vec()
        } else {
            free.iter()
                .filter(|m| {
                    m.path.clone().unwrap_or_else(|| OccurrencePath::root().child(Step::component(m.component))) == path
                })
                .map(|m| m.motion.as_str())
                .collect()
        };
        out.insert(path.to_string(), json!({
            "path": path, "parent": parent, "kind": kind, "name": s.doc.tree_label(row),
            "document": def.key.document, "configuration": def.key.configuration, "pinned": reference.map(|r| &r.pinned),
            "definition": { "document": def.key.document, "revision": def.key.revision, "quality": def.key.quality },
            "display": def.state.as_str(), "warning": warning(def), "status": freshness(def).0,
            "local": { "translation": local.translation.to_array(), "rotation": local.rotation.to_array() },
            "world": { "translation": world.translation.to_array(), "rotation": world.rotation.to_array() },
            "bounds": if bounds.is_empty() { Value::Null } else { json!({ "min": bounds.min.to_array(), "max": bounds.max.to_array() }) },
            "mates": mates, "free": motions,
            "flexible": flags.has(Flags::ASSEMBLY).then_some(flexible),
            "fixed": s.doc.is_fixed(&path),
            "suppressed": flags.has(Flags::SUPPRESSED),
        }));
    }
    Value::Object(out)
}

/// The accepted state, read without saving: what a refusal must leave exactly as it was.
/// Freshness, repair messages and timing are not part of it.
fn accepted_state(s: &AssemblySession) -> Value {
    let table = s.doc.table();
    let rows: Vec<_> = (1..table.len() as u32)
        .map(OccurrenceIndex)
        .filter(|r| !table.flags(*r).has(Flags::REMOVED))
        .map(|r| {
            let key = &s.doc.store().get(table.definition(r)).key;
            json!({
                "path": table.path(r), "document": key.document, "revision": key.revision,
                "local": lies_at(s, r).0, "world": lies_at(s, r).1,
            })
        })
        .collect();
    let mut definitions: Vec<_> = s
        .doc
        .store()
        .iter()
        .filter(|(i, _)| *i != s.doc.root())
        .map(|(_, d)| json!({ "document": d.key.document, "revision": d.key.revision, "quality": d.key.quality }))
        .collect();
    definitions.sort_by_key(Value::to_string);
    json!({
        "truth": s.doc.assembly(), "revision": s.doc.revision(), "geometry": s.doc.assembly().geometry_hash(),
        "rows": rows, "definitions": definitions, "dirty": s.doc.is_dirty(), "next_id": s.doc.assembly().next_id,
        "undo": { "label": s.doc.undo_label(), "depth": s.doc.undo_depth() },
        "redo": { "label": s.doc.redo_label(), "depth": s.doc.redo_depth() },
    })
}

/// Places one file, as Insert component does, at `placement` when one is given.
fn insert_one(state: &mut AppState, input: &Value) -> Result<Value, String> {
    let paths: Vec<&str> = input["paths"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let [file] = paths[..] else { return Err("paths names one file to insert".into()) };
    let placement = match &input["placement"] {
        Value::Null => None,
        p => Some(serde_json::from_value::<Placement>(p.clone()).map_err(|e| format!("the placement: {e}"))?),
    };
    if placement.is_some_and(|p| !(p.translation.is_finite() && p.rotation.is_finite() && p.rotation.length() > 0.5)) {
        return Err("a placement needs a finite translation and a unit rotation".into());
    }
    let revisions = state.revisions.clone();
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let path = place(s, &*revisions, &Placing::File(PathBuf::from(file)), placement)?;
    s.doc.finish_loading();
    s.select(Some(path.clone()));
    Ok(json!({ "inserted": path, "assembly": summary(state) }))
}

pub(crate) fn open(state: &mut AppState, path: PathBuf) -> Result<Value, String> {
    crate::tabs::give_way(state, &path)?;
    let mut doc = AssemblyDocument::open(&path, options(state)).map_err(|e| e.to_string())?;
    doc.finish_loading();
    let scene = Scene::new(&mut doc);
    show_opened(state, doc, scene);
    Ok(json!({ "opened": path, "assembly": summary(state) }))
}

pub(crate) fn step(state: &mut AppState, undo: bool) -> Result<Value, String> {
    if state.assembly.session.is_none() {
        return Err("no assembly is open".into());
    }
    let label = super::step(state, undo).ok_or(if undo {
        "nothing to undo in the assembly"
    } else {
        "nothing to redo in the assembly"
    })?;
    if let Some(s) = state.assembly.session.as_mut() {
        s.doc.finish_loading();
    }
    Ok(json!({ "done": label, "document": "assembly", "assembly": summary(state) }))
}

/// The occurrences a tool's `paths` lists.
fn listed(input: &Value) -> Result<Vec<soliddraft_assembly::OccurrencePath>, String> {
    let paths = input["paths"].as_array().into_iter().flatten();
    paths
        .map(|p| {
            let text = p.as_str().unwrap_or_default();
            text.parse().map_err(|e| format!("{text}: {e}"))
        })
        .collect()
}

pub(crate) fn set_fixed_tool(state: &mut AppState, input: &Value) -> Result<(), String> {
    let fixed = input["fixed"].as_bool().ok_or("fixed is true or false")?;
    set_fixed(state, &listed(input)?, fixed)
}

pub(crate) fn run(state: &mut AppState, name: &str, input: &Value) -> Option<Result<Value, String>> {
    Some(match name {
        "make_assembly" => from_part(state).map(|()| json!({ "assembly": summary(state) })),
        "show_assembly" => {
            if state.assembly.session.is_none() {
                return Some(Err("no assembly is open".into()));
            }
            crate::tabs::set_front(state, crate::app::Tab::Assembly);
            Ok(json!({ "assembly": summary(state) }))
        }
        "assembly_show_part" => {
            crate::tabs::set_front(state, crate::app::Tab::Viewport);
            Ok(json!({ "active": "part" }))
        }
        "insert_component" => insert_one(state, input),
        "assembly_delete_component" => listed(input)
            .and_then(|paths| delete_components(state, &paths))
            .map(|()| json!({ "assembly": summary(state) })),
        "assembly_set_suppressed" => input["suppressed"]
            .as_bool()
            .ok_or_else(|| "suppressed is true or false".to_owned())
            .and_then(|suppressed| set_suppressed(state, &listed(input)?, suppressed))
            .map(|said| json!({ "said": said, "assembly": summary(state) })),
        "assembly_set_fixed" => set_fixed_tool(state, input).map(|()| json!({ "assembly": summary(state) })),
        "assembly_update" => update_sources(state, None)
            .map(|report| {
                let nested = state.assembly.session.as_ref().map(nested_newer).unwrap_or_default();
                json!({
                    "updated": report.updated(), "unchanged": report.sources.len() - report.updated(),
                    "nested_newer": nested, "notes": report.notes,
                    "assembly": summary(state),
                })
            })
            .map_err(|report| match report.mate_refusal {
                Some(r) => refused(r),
                None if report.missing() > 0 => {
                    // A missing source is typed, naming the files it could not find.
                    let truth = state.assembly.session.as_ref().map(|s| s.doc.assembly());
                    let missing: Vec<String> = report
                        .sources
                        .iter()
                        .filter(|s| s.status == soliddraft_assembly::RefChange::Missing)
                        .map(|s| {
                            let source = truth.and_then(|t| t.source(s.source));
                            source.map_or_else(|| s.label.clone(), |x| x.document.path.clone())
                        })
                        .collect();
                    json!({ "refused": "missing_reference", "message": report.refusal, "cause": missing.join(", ") })
                        .to_string()
                }
                None => report.refusal.unwrap_or_default(),
            }),
        "assembly_save" => {
            let path = PathBuf::from(input["path"].as_str().unwrap_or_default());
            if DocKind::of_path(&path) != Some(DocKind::Assembly) {
                return Some(Err("the path must end in .dwasm".into()));
            }
            members::save(state, Some(&path)).map(|(saved, _)| {
                json!({
                    "saved": saved, "assembly": summary(state),
                })
            })
        }
        _ => return None,
    })
}
